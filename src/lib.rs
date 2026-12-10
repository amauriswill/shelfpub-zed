use zed_extension_api::{self as zed, Command, ContextServerId, Project, Result};

struct ShelfPubExtension;

impl zed::Extension for ShelfPubExtension {
    fn new() -> Self {
        Self
    }

    fn context_server_command(
        &mut self,
        context_server_id: &ContextServerId,
        _project: &Project,
    ) -> Result<Command> {
        match context_server_id.as_ref() {
            "shelfpub" => Ok(Command {
                command: "shelfpub-mcp".to_string(),
                args: Vec::new(),
                env: Vec::new(),
            }),
            other => Err(format!("Unknown context server ID: {other}")),
        }
    }
}

zed::register_extension!(ShelfPubExtension);
