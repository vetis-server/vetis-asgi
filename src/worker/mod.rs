//! ASGI worker implementation.
use pyo3::{
    Bound, Py, PyAny, PyResult, Python, pyclass, pymethods,
    types::{PyAnyMethods as _, PyBytes, PyDict, PyList, PyListMethods as _, PyModule},
};
use std::{
    net::SocketAddr,
    path::Path,
    sync::mpsc::{self, Receiver, Sender},
    thread::{self, JoinHandle},
};

pub(crate) mod pool;

const RUNNER: &std::ffi::CStr = c"\
async def run(app, scope, receive_callback, send_callback):
    async def receive():
        return receive_callback()
    async def send(message):
        send_callback(message)
    await app(scope, receive, send)
";

pub(crate) struct AsgiRequest {
    method: String,
    scheme: String,
    path: String,
    query_string: Vec<u8>,
    http_version: String,
    headers: Vec<(Vec<u8>, Vec<u8>)>,
    body: Vec<u8>,
    client: Option<SocketAddr>,
    server: Option<SocketAddr>,
}

#[derive(Debug)]
pub(crate) struct AsgiResponse {
    pub(crate) status: u16,
    pub(crate) headers: Vec<(Vec<u8>, Vec<u8>)>,
    pub(crate) body: Vec<u8>,
}

type Job = (AsgiRequest, Sender<Result<AsgiResponse, String>>);

/// One long-lived Python ASGI application worker.
pub(crate) struct AsgiWorker {
    sender: Sender<Job>,
    join: Option<JoinHandle<()>>,
}

impl AsgiWorker {
    /// Start a Python worker and wait until its application has been imported.
    pub(crate) fn new(directory: String, target: String) -> Result<Self, String> {
        let (sender, receiver) = mpsc::channel();
        let (ready_sender, ready_receiver) = mpsc::channel();
        let join = thread::Builder::new()
            .name(format!("asgi-{target}"))
            .spawn(move || worker_main(directory, target, receiver, ready_sender))
            .map_err(|error| format!("failed to start ASGI worker: {error}"))?;

        match ready_receiver.recv() {
            Ok(Ok(())) => Ok(Self { sender, join: Some(join) }),
            Ok(Err(error)) => {
                let _ = join.join();
                Err(error)
            }
            Err(error) => {
                let _ = join.join();
                Err(format!("ASGI worker exited during startup: {error}"))
            }
        }
    }

    /// Send a request to this worker and wait for its ASGI response.
    pub(crate) fn call(&self, request: AsgiRequest) -> Result<AsgiResponse, String> {
        let (reply_sender, reply_receiver) = mpsc::channel();
        self.sender
            .send((request, reply_sender))
            .map_err(|error| format!("ASGI worker is not available: {error}"))?;
        reply_receiver
            .recv()
            .map_err(|error| format!("ASGI worker dropped its response: {error}"))?
    }
}

impl Drop for AsgiWorker {
    fn drop(&mut self) {
        // Dropping the sender closes the worker's receive loop. Do not join here:
        // other pool references can still be waiting on a request to finish.
        self.sender = mpsc::channel().0;
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn worker_main(
    directory: String,
    target: String,
    receiver: Receiver<Job>,
    ready: Sender<Result<(), String>>,
) {
    let app = match load_app(&directory, &target) {
        Ok(app) => {
            let _ = ready.send(Ok(()));
            app
        }
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };

    while let Ok((request, reply)) = receiver.recv() {
        let result = invoke_app(&app, request);
        let _ = reply.send(result);
    }
}

fn load_app(directory: &str, target: &str) -> Result<Py<PyAny>, String> {
    let (module_name, attribute) = target
        .split_once(':')
        .ok_or_else(|| "ASGI target must use the module:callable form".to_owned())?;
    if module_name
        .trim()
        .is_empty()
        || attribute
            .trim()
            .is_empty()
    {
        return Err("ASGI target must include a module and callable".to_owned());
    }

    Python::attach(|py| -> PyResult<Py<PyAny>> {
        let sys = PyModule::import(py, "sys")?;
        let path = sys.getattr("path")?;
        path.call_method1(
            "insert",
            (
                0,
                Path::new(directory)
                    .to_string_lossy()
                    .as_ref(),
            ),
        )?;
        let module = PyModule::import(py, module_name)?;
        Ok(module
            .getattr(attribute)?
            .unbind())
    })
    .map_err(|error| format!("failed to import ASGI target `{target}`: {error}"))
}

fn invoke_app(app: &Py<PyAny>, request: AsgiRequest) -> Result<AsgiResponse, String> {
    Python::attach(|py| -> PyResult<AsgiResponse> {
        let scope = PyDict::new(py);
        scope.set_item("type", "http")?;
        scope.set_item("asgi", [("version", "3.0"), ("spec_version", "2.3")])?;
        scope.set_item("http_version", request.http_version)?;
        scope.set_item("method", request.method)?;
        scope.set_item("scheme", request.scheme)?;
        scope.set_item("path", request.path.clone())?;
        scope.set_item(
            "raw_path",
            PyBytes::new(
                py,
                request
                    .path
                    .as_bytes(),
            ),
        )?;
        scope.set_item("query_string", PyBytes::new(py, &request.query_string))?;

        let headers = PyList::empty(py);
        for (name, value) in request.headers {
            headers.append((PyBytes::new(py, &name), PyBytes::new(py, &value)))?;
        }
        scope.set_item("headers", headers)?;
        if let Some(client) = request.client {
            scope.set_item(
                "client",
                (
                    client
                        .ip()
                        .to_string(),
                    client.port(),
                ),
            )?;
        }
        if let Some(server) = request.server {
            scope.set_item(
                "server",
                (
                    server
                        .ip()
                        .to_string(),
                    server.port(),
                ),
            )?;
        }

        let receive = Py::new(py, AsgiReceive { body: request.body, consumed: false })?;
        let send = Py::new(py, AsgiSend::default())?;
        let runner = PyModule::from_code(py, RUNNER, c"main.py", c"app")?;
        let coroutine = runner
            .getattr("run")?
            .call1((app.bind(py), scope, receive, send.clone_ref(py)))?;
        PyModule::import(py, "asyncio")?.call_method1("run", (coroutine,))?;
        let sent = send.borrow(py);
        if sent.status == 0 {
            return Err(pyo3::exceptions::PyRuntimeError::new_err(
                "ASGI application completed without sending http.response.start",
            ));
        }
        Ok(AsgiResponse {
            status: sent.status,
            headers: sent.headers.clone(),
            body: sent.body.clone(),
        })
    })
    .map_err(|error| format!("ASGI application failed: {error}"))
}

#[pyclass]
struct AsgiReceive {
    body: Vec<u8>,
    consumed: bool,
}

#[pymethods]
impl AsgiReceive {
    fn __call__<'py>(&mut self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let event = PyDict::new(py);
        event.set_item("type", "http.request")?;
        event.set_item("body", PyBytes::new(py, &self.body))?;
        event.set_item("more_body", false)?;
        self.consumed = true;
        Ok(event)
    }
}

#[pyclass]
#[derive(Default)]
struct AsgiSend {
    status: u16,
    headers: Vec<(Vec<u8>, Vec<u8>)>,
    body: Vec<u8>,
}

#[pymethods]
impl AsgiSend {
    fn __call__(&mut self, py: Python<'_>, message: &Bound<'_, PyDict>) -> PyResult<()> {
        let kind: String = message
            .get_item("type")?
            .extract()?;
        match kind.as_str() {
            "http.response.start" => {
                self.status = message
                    .get_item("status")?
                    .extract()?;
                let headers = message.get_item("headers")?;
                for pair in headers.try_iter()? {
                    let pair = pair?;
                    let pair = pair.cast::<pyo3::types::PyTuple>()?;
                    let name: Vec<u8> = pair
                        .get_item(0)?
                        .extract()?;
                    let value: Vec<u8> = pair
                        .get_item(1)?
                        .extract()?;
                    self.headers
                        .push((name, value));
                }
            }
            "http.response.body" => {
                let body = message.get_item("body")?;
                self.body
                    .extend(body.extract::<Vec<u8>>()?);
            }
            other => {
                return Err(pyo3::exceptions::PyValueError::new_err(format!(
                    "unsupported ASGI event `{other}`"
                )));
            }
        }
        let _ = py;
        Ok(())
    }
}

/// Convert a Vetis request into the metadata consumed by an ASGI application.
pub(crate) fn request_for_worker(
    method: &http::Method,
    uri: &http::Uri,
    version: http::Version,
    headers: &http::HeaderMap,
    body: Vec<u8>,
) -> AsgiRequest {
    let headers = headers
        .iter()
        .map(|(name, value)| {
            (
                name.as_str()
                    .as_bytes()
                    .to_vec(),
                value
                    .as_bytes()
                    .to_vec(),
            )
        })
        .collect();
    AsgiRequest {
        method: method
            .as_str()
            .to_owned(),
        scheme: uri
            .scheme_str()
            .unwrap_or("http")
            .to_owned(),
        path: uri
            .path()
            .to_owned(),
        query_string: uri
            .query()
            .unwrap_or_default()
            .as_bytes()
            .to_vec(),
        http_version: match version {
            http::Version::HTTP_10 => "1.0",
            http::Version::HTTP_11 => "1.1",
            http::Version::HTTP_2 => "2",
            http::Version::HTTP_3 => "3",
            _ => "1.1",
        }
        .to_owned(),
        headers,
        body,
        client: None,
        server: None,
    }
}
