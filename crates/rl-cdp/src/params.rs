//! What DevTools methods need: one table, checked before a command runs, so that a missing or wrong value is an error and not
//! a zero, a default or silence. Only methods that would otherwise accept such input are listed; the others check for themselves.
use serde_json::Value;

/// `name:type`, `name?:type` when it may be left out. n = number, b = bool, s = string, a = list, l = list of strings, o = object.
fn needs(method: &str) -> &'static str {
    match method {
        "Browser.getWindowBounds" => "windowId:n",
        "Browser.setWindowBounds" => "windowId:n bounds:o bounds.width?:n bounds.height?:n bounds.left?:n bounds.top?:n bounds.windowState?:s",
        "DOM.getDocument" | "DOM.getFlattenedDocument" | "DOM.describeNode" | "DOM.requestChildNodes" => "depth?:n pierce?:b",
        "DOM.getNodeForLocation" => "x:n y:n",
        "DOM.pushNodesByBackendIdsToFrontend" => "backendNodeIds:a",
        "DOM.setFileInputFiles" => "files:l",
        "Emulation.setCPUThrottlingRate" => "rate:n",
        "Emulation.setDeviceMetricsOverride" => "width:n height:n deviceScaleFactor:n mobile:b screenWidth?:n screenHeight?:n screenOrientation?:o screenOrientation.type?:s screenOrientation.angle?:n",
        "Emulation.setEmitTouchEventsForMouse" | "Emulation.setFocusEmulationEnabled" => "enabled:b",
        "Emulation.setEmulatedMedia" => "media?:s features?:a",
        "Emulation.setScriptExecutionDisabled" => "value:b",
        "Emulation.setTouchEmulationEnabled" => "enabled:b maxTouchPoints?:n",
        "Emulation.setVisibleSize" => "width:n height:n",
        "Fetch.continueRequest" | "Fetch.continueResponse" => "requestId:s",
        "Fetch.continueWithAuth" => "requestId:s authChallengeResponse:o",
        "Fetch.failRequest" => "requestId:s errorReason:s",
        "Fetch.fulfillRequest" => "requestId:s responseCode:n body?:s",
        "Input.dispatchDragEvent" => "type:s x:n y:n data:o",
        "Input.dispatchKeyEvent" => "type:s modifiers?:n autoRepeat?:b text?:s key?:s code?:s",
        "Input.dispatchMouseEvent" => "type:s x:n y:n modifiers?:n button?:s clickCount?:n deltaX?:n deltaY?:n",
        "Input.dispatchTouchEvent" => "type:s touchPoints:a modifiers?:n",
        "Input.setIgnoreInputEvents" => "ignore:b",
        "Input.setInterceptDrags" => "enabled:b",
        "Input.synthesizeTapGesture" => "x:n y:n tapCount?:n",
        "Log.startViolationsReport" => "config:a",
        "Network.emulateNetworkConditions" => "offline:b latency:n downloadThroughput:n uploadThroughput:n",
        "Network.getCookies" => "urls?:l",
        "Network.setBlockedURLs" => "urls?:l",
        "Network.setBypassServiceWorker" => "bypass:b",
        "Network.setCacheDisabled" => "cacheDisabled:b",
        "Page.captureScreenshot" => "format?:s quality?:n clip?:o fromSurface?:b captureBeyondViewport?:b",
        "Page.createIsolatedWorld" => "frameId:s worldName?:s",
        "Page.reload" => "ignoreCache?:b",
        "Page.screencastFrameAck" => "sessionId:n",
        "Page.setBypassCSP" | "Page.setInterceptFileChooserDialog" | "Page.setLifecycleEventsEnabled" => "enabled:b",
        "Page.setDocumentContent" => "frameId:s html:s",
        "Performance.setTimeDomain" => "timeDomain:s",
        "Runtime.callFunctionOn" => "functionDeclaration:s executionContextId?:n returnByValue?:b awaitPromise?:b arguments?:a",
        "Runtime.evaluate" => "expression:s contextId?:n returnByValue?:b awaitPromise?:b timeout?:n",
        "Security.setIgnoreCertificateErrors" => "ignore:b",
        "Target.createTarget" => "url:s width?:n height?:n browserContextId?:s",
        "Target.setAutoAttach" => "autoAttach:b waitForDebuggerOnStart:b flatten?:b",
        "Target.setDiscoverTargets" => "discover:b",
        _ => "",
    }
}

/// The text of the error, if there is one. `null` counts as left out.
pub fn check(method: &str, p: &Value) -> Result<(), String> {
    for field in needs(method).split_ascii_whitespace() {
        let (name, kind) = field.split_once(':').unwrap_or((field, "")); let optional = name.ends_with('?'); let name = name.trim_end_matches('?');
        let v = name.split('.').fold(p, |v, k| &v[k]);
        if v.is_null() && optional { continue }
        let (ok, what) = match kind {
            "n" => (v.is_number(), "number"), "b" => (v.is_boolean(), "bool"), "s" => (v.is_string(), "string"), "o" => (v.is_object(), "object"), "a" => (v.is_array(), "array"),
            _ => (v.as_array().is_some_and(|l| l.iter().all(Value::is_string)), "array of strings"),
        };
        if !ok { return Err(format!("Invalid parameters: {name}: {what} value expected")) }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn missing_and_wrong_values() {
        assert_eq!(check("Input.setInterceptDrags", &json!({})), Err("Invalid parameters: enabled: bool value expected".into()));
        assert_eq!(check("Browser.setWindowBounds", &json!({ "windowId": 1, "bounds": { "width": "x" } })), Err("Invalid parameters: bounds.width: number value expected".into()));
        assert_eq!(check("Network.setBlockedURLs", &json!({ "urls": [5] })), Err("Invalid parameters: urls: array of strings value expected".into()));
        for (m, p) in [("Browser.setWindowBounds", json!({ "windowId": 1, "bounds": {} })), ("Page.reload", json!({ "ignoreCache": null })), ("Page.reload", json!({})), ("Page.enable", json!({ "x": 1 }))] { assert_eq!(check(m, &p), Ok(())); }
    }
}
