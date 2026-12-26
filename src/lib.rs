#![doc = include_str!("../README.md")]
#![deny(missing_docs)]
use cel::Context;
use http::{HeaderValue, StatusCode};
use http_body_util::BodyExt as _;
use serde::{Deserialize, Serialize};
use vetis::{
    Request, Response, Str, ToCompactString as _, VetisFutureResult, VetisHook, VetisResult,
    errors::{ConfigError, VetisError},
    hook::{Hook, HookConfig, HookPhase},
    matcher::{Matcher, MatcherConfig},
};

mod tests;
mod worker;

/// Builder for creating `AsgiHookConfig` instances.
#[derive(Deserialize)]
pub struct AsgiHookConfigBuilder<'a> {
    matcher: Option<Box<dyn MatcherConfig>>,
    directory: &'a str,
    application: &'a str,
}

impl<'a> AsgiHookConfigBuilder<'a> {
    /// Set a request matcher.
    pub fn matcher<M>(mut self, matcher: M) -> Self
    where
        M: MatcherConfig + Send + Sync + 'static,
    {
        self.matcher = Some(Box::new(matcher));
        self
    }

    /// Set the Python import directory added to `sys.path` by each worker.
    pub fn directory(mut self, directory: &'a str) -> Self {
        self.directory = directory;
        self
    }

    /// Set the ASGI application as `module:callable` (for example `myapp:app`).
    pub fn application(mut self, application: &'a str) -> Self {
        self.application = application;
        self
    }

    /// Build and validate the hook configuration.
    pub fn build(self) -> VetisResult<AsgiHookConfig> {
        if self
            .directory
            .is_empty()
        {
            return Err(VetisError::config(ConfigError::Hook(
                "Directory cannot be empty".to_compact_string(),
            )));
        }
        if self
            .application
            .is_empty()
            || !self
                .application
                .contains(':')
        {
            return Err(VetisError::config(ConfigError::Hook(
                "Target must use the module:callable form".to_compact_string(),
            )));
        }
        Ok(AsgiHookConfig {
            matcher: self.matcher,
            directory: self
                .directory
                .to_compact_string(),
            application: self
                .application
                .to_compact_string(),
        })
    }
}

/// Configuration for an ASGI application hook.
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct AsgiHookConfig {
    matcher: Option<Box<dyn MatcherConfig>>,
    directory: Str,
    application: Str,
}

#[typetag::serde(name = "asgi")]
impl HookConfig for AsgiHookConfig {
    fn matcher(&self) -> Option<&dyn MatcherConfig> {
        self.matcher
            .as_ref()
            .map(|matcher| matcher.as_ref())
    }

    fn boxed_clone(&self) -> Box<dyn HookConfig> {
        Box::new(self.clone())
    }

    fn boxed_hook(&self) -> Box<dyn VetisHook> {
        Box::new(AsgiHook::new(self.clone()))
    }
}

impl AsgiHookConfig {
    /// Create a builder with the current directory and `app:app` as defaults.
    pub fn builder<'a>() -> AsgiHookConfigBuilder<'a> {
        AsgiHookConfigBuilder { matcher: None, directory: ".", application: "main:app" }
    }

    /// Return the Python import directory.
    pub fn directory(&self) -> &str {
        &self.directory
    }

    /// Return the configured ASGI application.
    pub fn application(&self) -> &str {
        &self.application
    }
}

/// Hook that dispatches matching requests to a running Python ASGI worker.
pub struct AsgiHook {
    config: AsgiHookConfig,
    matcher: Option<Box<dyn Matcher>>,
    pool: Option<std::sync::Arc<worker::pool::AsgiWorkerPool>>,
}

unsafe impl Send for AsgiHook {}
unsafe impl Sync for AsgiHook {}

impl AsgiHook {
    /// Create a hook from its configuration.
    pub fn new(config: AsgiHookConfig) -> Self {
        Self { config, matcher: None, pool: None }
    }

    /// Return the hook configuration.
    pub fn config(&self) -> &AsgiHookConfig {
        &self.config
    }

    /// Return mutable hook configuration.
    pub fn config_mut(&mut self) -> &mut AsgiHookConfig {
        &mut self.config
    }
}

impl Hook for AsgiHook {
    fn init<'a>(&'a mut self) -> VetisFutureResult<'a, ()> {
        Box::pin(async move {
            self.matcher = self
                .config
                .matcher()
                .map(|matcher_config| matcher_config.boxed_matcher());
            self.pool = Some(
                worker::pool::get_or_start(
                    &self
                        .config
                        .directory,
                    &self
                        .config
                        .application,
                )
                .map_err(VetisError::hook)?,
            );
            Ok(())
        })
    }

    fn has_matches(&self, context: &Context) -> bool {
        self.matcher
            .as_ref()
            .is_none_or(|matcher| matcher.is_match(context))
    }

    fn phase(&self) -> HookPhase {
        HookPhase::Content
    }

    fn matcher_mut(&mut self) -> Option<&mut Box<dyn Matcher>> {
        self.matcher
            .as_mut()
    }

    fn handle<'a>(
        &'a self,
        request: Request,
        _response: Option<Response>,
    ) -> VetisFutureResult<'a, (Request, Option<Response>)> {
        Box::pin(async move {
            let pool = self
                .pool
                .as_ref()
                .ok_or_else(|| VetisError::hook("ASGI hook has not been initialized"))?;
            let (parts, body) = request.into_parts();
            let body = body
                .collect()
                .await
                .map_err(|error| VetisError::hook(format!("failed to read request body: {error}")))?
                .to_bytes();
            let worker_request = worker::request_for_worker(
                &parts.method,
                &parts.uri,
                parts.version,
                &parts.headers,
                body.to_vec(),
            );
            let worker_response = pool
                .call(worker_request)
                .map_err(VetisError::hook)?;

            let mut response = Response::builder().status(
                StatusCode::from_u16(worker_response.status).map_err(|error| {
                    VetisError::hook(format!("ASGI application returned invalid status: {error}"))
                })?,
            );
            for (name, value) in worker_response.headers {
                let name = http::header::HeaderName::from_bytes(&name)
                    .map_err(|error| VetisError::hook(error.to_string()))?;
                let value = HeaderValue::from_bytes(&value)
                    .map_err(|error| VetisError::hook(error.to_string()))?;
                response = response.header(name, value);
            }
            let response = response.bytes(&worker_response.body);
            Ok((Request::from_parts(parts, hyper_body_utils::HttpBody::empty()), Some(response)))
        })
    }
}
