//! Pure Studio preview. Only the bundled study and posted JSON are inputs.
//! No pack path, game bridge or writable destination enters this module.
use backlot_stage::prop_tracks::PropTrack;
use serde::Deserialize;

use super::{json_err_tuple, json_ok_tuple};

pub(super) const STUDY: &[u8] =
    include_bytes!("../../backlot-stage/src/prop_tracks/handoff_study.json");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewRequest {
    track: PropTrack,
    tick: u32,
}

pub(super) fn preview(body: &[u8]) -> (&'static str, &'static str, Vec<u8>) {
    let result = serde_json::from_slice::<PreviewRequest>(body)
        .map_err(|err| err.to_string())
        .and_then(|request| request.track.sample(request.tick));
    match result {
        Ok(sample) => json_ok_tuple(&sample),
        Err(message) => json_err_tuple("400 Bad Request", message),
    }
}

#[cfg(test)]
mod tests {
    use super::super::dispatch_http_request;
    use serde_json::{json, Value};
    use std::path::Path;

    fn request(method: &str, route: &str, data: Value, expected: &str) -> Value {
        let (status, mime, bytes) = dispatch_http_request(
            method,
            route,
            &serde_json::to_vec(&data).unwrap(),
            Path::new("unused"),
            0,
        );
        assert_eq!(status, expected);
        assert_eq!(mime, "application/json");
        serde_json::from_slice(&bytes).unwrap()
    }

    #[test]
    fn studio_prop_study_supports_edits_and_rejects_paths_and_broken_transfers() {
        let mut track = request("GET", "/api/prop-study", Value::Null, "200 OK");
        let route = "/api/prop-sample";
        let before = request("POST", route, json!({"track":track,"tick":60}), "200 OK");
        assert_eq!(before["contacts"][2]["active"], true);
        track["contacts"][2]["start"] = json!(62);
        track["contacts"][2]["mode"] = json!("shared");
        let after = request("POST", route, json!({"track":track,"tick":60}), "200 OK");
        assert_eq!(after["world"], before["world"]);
        assert_eq!(after["contacts"][2]["active"], false);
        assert_eq!(after["contacts"][2]["mode"], "shared");
        request(
            "POST",
            route,
            json!({"track":track,"tick":60,"path":"manifest.toml"}),
            "400 Bad Request",
        );
        track["contacts"][2]["start"] = json!(73);
        let error = request(
            "POST",
            route,
            json!({"track":track,"tick":60}),
            "400 Bad Request",
        );
        assert!(error["error"].as_str().unwrap().contains("overlapping"));
    }
}
