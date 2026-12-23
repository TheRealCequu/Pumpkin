//! The log of Paper and its plugins.

use tracing::{debug, error, info, trace, warn};

use crate::{
    host::ffi::CallResult,
    proto::patchbukkit::log::{LogLevel, SendLogRequest},
};

pub fn send_log(request: SendLogRequest) -> CallResult<()> {
    let level = request.level();
    let text = match request.logger_name.as_str() {
        "" | "Minecraft" | "Server" | "STDOUT" | "STDERR" => request.message,
        // Plugins put their name into the message or use it as the name of their logger.
        name if request.message.starts_with(&format!("[{name}]")) => request.message,
        name => format!(
            "[{}] {}",
            name.rsplit('.').next().unwrap_or(name),
            request.message
        ),
    };
    match level {
        LogLevel::Severe => error!("{text}"),
        LogLevel::Warning => warn!("{text}"),
        LogLevel::Info => info!("{text}"),
        LogLevel::Config | LogLevel::Fine => debug!("{text}"),
        LogLevel::Finer | LogLevel::Finest => trace!("{text}"),
        LogLevel::Off => {}
    }
    Ok(())
}
