/// ASGI worker implementation

pub struct AsgiWorker {
    directory: String,

    target: String,
}

impl AsgiWorker {
    /// Create a new ASGI worker

    pub fn new(directory: String, target: String) -> AsgiWorker {
        AsgiWorker { directory, target }
    }

    /// Get the directory

    pub fn directory(&self) -> &String {
        &self.directory
    }

    /// Get the target

    pub fn target(&self) -> &String {
        &self.target
    }
}
