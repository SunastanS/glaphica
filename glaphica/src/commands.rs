use std::{
    fs,
    os::unix::net::UnixDatagram,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub fn listen(root: &Path) -> Result<UnixDatagram, String> {
    let path = root.join(".glaphica.sock");
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    let socket = UnixDatagram::bind(path).map_err(|e| e.to_string())?;
    socket.set_nonblocking(true).map_err(|e| e.to_string())?;
    Ok(socket)
}

pub fn send(root: &Path, operation: &str, name: &str) -> Result<String, String> {
    let request = serde_yaml_ng::to_string(&(operation, name)).map_err(|e| e.to_string())?;
    if request.len() > 8192 {
        return Err("resource command is too long".into());
    }
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path =
        std::env::temp_dir().join(format!("glaphica-{}-{timestamp}.sock", std::process::id()));
    let socket = UnixDatagram::bind(&path).map_err(|e| e.to_string())?;
    let result = (|| {
        socket.connect(root.join(".glaphica.sock")).map_err(|e| {
            format!("no editor session is accepting commands for this workspace: {e}")
        })?;
        socket
            .set_read_timeout(Some(Duration::from_secs(30)))
            .map_err(|e| e.to_string())?;
        socket.send(request.as_bytes()).map_err(|e| e.to_string())?;
        let mut buffer = [0; 8192];
        let count = socket
            .recv(&mut buffer)
            .map_err(|e| format!("no reply; command outcome is unknown: {e}"))?;
        let reply = String::from_utf8_lossy(&buffer[..count]);
        if let Some(message) = reply.strip_prefix("OK\n") {
            Ok(message.to_owned())
        } else {
            Err(reply.strip_prefix("ERR\n").unwrap_or(&reply).to_owned())
        }
    })();
    let _ = fs::remove_file(path);
    result
}
