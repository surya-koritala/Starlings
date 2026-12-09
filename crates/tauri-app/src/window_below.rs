//! `desktop_window_below`: the application window right behind the
//! Starlings window, for the agent's `read_window_below` tool. Names and
//! bounds only; nothing is captured. macOS asks the window server through
//! JavaScript for Automation, Linux (X11) asks `xprop`.

use serde_json::{json, Value};

#[cfg(target_os = "macos")]
const MAC_SCRIPT: &str = r#"
ObjC.import('CoreGraphics');
function run(argv) {
  const own = Number(argv[0]);
  const list = ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo($.kCGWindowListOptionOnScreenOnly | $.kCGWindowListExcludeDesktopElements, 0)));
  const shown = list.filter(w => w.kCGWindowLayer === 0);
  const at = shown.findIndex(w => w.kCGWindowOwnerPID === own);
  const below = shown.slice(at + 1).find(w => w.kCGWindowOwnerPID !== own);
  if (!below) return 'null';
  const b = below.kCGWindowBounds || {};
  return JSON.stringify({ app: below.kCGWindowOwnerName || '', title: below.kCGWindowName || '', bounds: { x: b.X, y: b.Y, width: b.Width, height: b.Height } });
}
"#;

#[cfg(target_os = "macos")]
fn probe() -> Result<Value, String> {
    let output = std::process::Command::new("osascript")
        .args(["-l", "JavaScript", "-e", MAC_SCRIPT])
        .arg(std::process::id().to_string())
        .output()
        .map_err(|error| format!("osascript: {error}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    serde_json::from_slice(&output.stdout).map_err(|error| error.to_string())
}

#[cfg(target_os = "linux")]
fn xprop(args: &[&str]) -> Result<String, String> {
    let output = std::process::Command::new("xprop")
        .args(args)
        .output()
        .map_err(|error| format!("xprop is needed to name the window below ({error})"))?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The quoted values of an `xprop` line (`NAME(TYPE) = "a", "b"`).
#[cfg(any(target_os = "linux", test))]
fn quoted(line: &str) -> Vec<String> {
    line.split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect()
}

#[cfg(target_os = "linux")]
fn probe() -> Result<Value, String> {
    let stacking = xprop(&["-root", "_NET_CLIENT_LIST_STACKING"])?;
    let ids: Vec<&str> = stacking
        .split_once('#')
        .map(|(_, ids)| ids.split(',').map(str::trim).collect())
        .ok_or("the window manager does not report window stacking (X11 only)")?;
    let own = std::process::id().to_string();
    let mut seen = false;
    // Top-most last; walk down from the top past the Starlings window.
    for id in ids.iter().rev() {
        let props = xprop(&["-id", id, "_NET_WM_PID", "WM_CLASS", "_NET_WM_NAME"])?;
        let pid = props
            .lines()
            .find(|line| line.starts_with("_NET_WM_PID"))
            .and_then(|line| line.rsplit(' ').next())
            .unwrap_or_default();
        if pid == own {
            seen = true;
            continue;
        }
        if !seen {
            continue;
        }
        let field = |name: &str| {
            props
                .lines()
                .find(|line| line.starts_with(name))
                .map(quoted)
        };
        let app = field("WM_CLASS").and_then(|names| names.last().cloned());
        let title = field("_NET_WM_NAME").and_then(|names| names.first().cloned());
        return Ok(
            json!({"app": app.unwrap_or_default(), "title": title.unwrap_or_default(), "bounds": null}),
        );
    }
    Ok(Value::Null)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn probe() -> Result<Value, String> {
    Err("naming the window below is not available on this system".into())
}

/// The window behind the Starlings window: `{window, platform}`.
#[tauri::command]
pub async fn desktop_window_below() -> Result<Value, String> {
    let window = tauri::async_runtime::spawn_blocking(probe)
        .await
        .map_err(|error| error.to_string())??;
    let mut answer = json!({"window": window, "platform": std::env::consts::OS});
    if window.is_null() {
        answer["note"] = json!("no other window is behind the Starlings window");
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    #[test]
    fn xprop_values_are_read_between_quotes() {
        assert_eq!(
            super::quoted(r#"WM_CLASS(STRING) = "code", "Code""#),
            vec!["code".to_string(), "Code".to_string()]
        );
    }
}
