//! Configuration for the MCP Bridge plugin.
//!
//! This module provides configuration options for customizing the plugin behavior,
//! including the WebSocket server bind address.

/// Configuration for the MCP Bridge plugin.
#[derive(Clone, Debug)]
pub struct Config {
    /// The address to bind the WebSocket server to.
    /// Default and only accepted address: "127.0.0.1"
    /// Use "127.0.0.1" for localhost-only access.
    pub bind_address: String,
    /// The base port for the WebSocket server.
    /// Default and only accepted port: 9323. Port conflicts fail setup.
    pub base_port: u16,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bind_address: "127.0.0.1".to_string(),
            base_port: 9323,
        }
    }
}

impl Config {
    /// Creates a new configuration with the specified bind address.
    pub fn new(bind_address: &str) -> Self {
        Self {
            bind_address: bind_address.to_string(),
            base_port: 9323,
        }
    }

    /// Creates a configuration that binds to localhost only.
    pub fn localhost_only() -> Self {
        Self {
            bind_address: "127.0.0.1".to_string(),
            base_port: 9323,
        }
    }
}

/// Builder for creating a configured MCP Bridge plugin.
///
/// # Examples
///
/// ```rust,ignore
/// use tauri_plugin_mcp_bridge::Builder;
///
/// // Default: binds only to authenticated loopback port 9323
/// let plugin: tauri::plugin::TauriPlugin<tauri::Wry> = Builder::new().build();
///
/// // Localhost only:
/// let plugin: tauri::plugin::TauriPlugin<tauri::Wry> = Builder::new()
///     .bind_address("127.0.0.1")
///     .build();
/// ```
pub struct Builder {
    config: Config,
}

impl Default for Builder {
    fn default() -> Self {
        Self::new()
    }
}

impl Builder {
    /// Creates a new builder with default configuration.
    pub fn new() -> Self {
        Self {
            config: Config::default(),
        }
    }

    /// Sets the bind address for the WebSocket server.
    ///
    /// # Arguments
    ///
    /// * `addr` - The address to bind to (e.g., "0.0.0.0" or "127.0.0.1")
    ///
    /// # Examples
    ///
    /// ```rust
    /// use tauri_plugin_mcp_bridge::Builder;
    ///
    /// let builder = Builder::new().bind_address("127.0.0.1");
    /// ```
    pub fn bind_address(mut self, addr: &str) -> Self {
        self.config.bind_address = addr.to_string();
        self
    }

    /// Sets the base port for the WebSocket server.
    ///
    /// Only port 9323 is accepted; no port scanning.
    ///
    /// # Arguments
    ///
    /// * `port` - The base port number (e.g., 9223)
    ///
    /// # Examples
    ///
    /// ```rust
    /// use tauri_plugin_mcp_bridge::Builder;
    ///
    /// let builder = Builder::new().base_port(9323);
    /// ```
    pub fn base_port(mut self, port: u16) -> Self {
        self.config.base_port = port;
        self
    }

    /// Builds the plugin with the configured options.
    pub fn build<R: tauri::Runtime>(self) -> tauri::plugin::TauriPlugin<R> {
        crate::init_with_config(self.config)
    }
}
