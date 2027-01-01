use rmcp::{
    ServerHandler, ServiceExt,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, Implementation, ServerCapabilities, ServerConfig},
    schemars, tool, tool_handler, tool_router,
};
use serde_json::json;
use wair_core::control::Request;

#[derive(Clone)]
struct AirPods {
    tool_router: ToolRouter<Self>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Device {
    /// Bluetooth address from list_devices (12 hex digits).
    address: String,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct ListeningMode {
    #[schemars(extend("enum" = ["off", "transparency", "adaptive", "anc"]))]
    mode: String,
}

async fn call(request: Result<Request, &'static str>) -> CallToolResult {
    let result = match request {
        Ok(request) => tokio::task::spawn_blocking(move || super::execute(request)).await.unwrap_or_else(|e| Err(e.to_string())),
        Err(message) => Err(message.into()),
    };
    match result {
        Ok(value) => CallToolResult::structured(value),
        Err(message) => CallToolResult::structured_error(json!({"error": message})),
    }
}

#[tool_router]
impl AirPods {
    /// Get the active AirPods, battery levels, listening mode, in-ear state and heart rate if streaming.
    #[tool(annotations(read_only_hint = true))]
    async fn get_status(&self) -> CallToolResult {
        call(Ok(Request::Status)).await
    }

    /// List paired AirPods with Bluetooth addresses and connection states.
    #[tool(annotations(read_only_hint = true))]
    async fn list_devices(&self) -> CallToolResult {
        call(Ok(Request::Devices)).await
    }

    /// Read battery percentages and charging state. Null means the level is unknown.
    #[tool(annotations(read_only_hint = true))]
    async fn get_battery(&self) -> CallToolResult {
        call(Ok(Request::Battery)).await
    }

    /// Request connection to a paired device. Check get_status for completion.
    #[tool]
    async fn connect(&self, Parameters(device): Parameters<Device>) -> CallToolResult {
        call(super::connect(&device.address)).await
    }

    /// Request disconnection of the active AirPods. Check get_status for completion.
    #[tool]
    async fn disconnect(&self) -> CallToolResult {
        call(Ok(Request::Disconnect)).await
    }

    /// Set the active AirPods listening mode. Use anc for noise cancellation.
    #[tool]
    async fn set_listening_mode(&self, Parameters(input): Parameters<ListeningMode>) -> CallToolResult {
        call(super::mode(&input.mode)).await
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for AirPods {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("super-airpods", env!("CARGO_PKG_VERSION")))
            .with_instructions("Control the running super-airpods tray app on this Windows desktop.")
    }
}

#[tokio::main(flavor = "current_thread")]
pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let server = AirPods { tool_router: AirPods::tool_router() };
    server.serve(rmcp::transport::stdio()).await?.waiting().await?;
    Ok(())
}
