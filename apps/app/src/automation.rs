#[tauri::command]
pub fn automation_status(webview: tauri::Webview) -> Result<theseus::automation::Session, String> {
    if webview.label() != "main" {
        return Err("Automation status is only available to the main webview".to_owned());
    }
    let url = webview.url().map_err(|error| error.to_string())?;
    let local = (url.scheme() == "http" && url.host_str() == Some("localhost") && url.port() == Some(8064))
        || (url.scheme() == "tauri" && url.host_str() == Some("localhost"))
        || (url.scheme() == "http" && url.host_str() == Some("tauri.localhost"));
    if !local {
        return Err("Automation status is only available to the local application".to_owned());
    }
    theseus::automation::session().cloned().map_err(|error| error.to_string())
}

pub fn create_main_window(app: &tauri::App) -> anyhow::Result<()> {
    let session = theseus::automation::session()?;
    let config = app.config().app.windows.iter()
        .find(|window| window.label == "main")
        .ok_or_else(|| anyhow::anyhow!("Automation main window is missing"))?;
    anyhow::ensure!(!config.create, "Automation main window must use the validated data directory");
    tauri::WebviewWindowBuilder::from_config(app, config)?
        .data_directory(session.webview_dir.clone())
        .build()?;
    Ok(())
}
