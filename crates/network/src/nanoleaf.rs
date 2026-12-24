//! Nanoleaf panels and lines: HTTP to set up, UDP for colours.

use crate::*;
use serde_json::json;
use std::net::UdpSocket;

const PORT: u16 = 16021;
/// The first Light Panels speak an older version of the streaming protocol.
const OLD: &str = "NL22";

fn url(light: &NetLight, path: &str) -> String {
    format!("http://{}/api/v1/{path}", with_port(&light.address, PORT))
}

/// False until somebody holds the power button.
pub fn pair(light: &mut NetLight) -> Res<bool> {
    let answer = http("POST", &url(light, "new"), None)?;
    match (answer.status, answer.body["auth_token"].as_str()) {
        (200, Some(token)) => light.token = token.into(),
        (401 | 403, _) => return Ok(false),
        _ => return Err("This doesn’t look like a Nanoleaf controller".into()),
    }
    Ok(true)
}

fn info(light: &NetLight) -> Res<Value> {
    let answer = http("GET", &url(light, &light.token), None)?;
    match answer.status {
        200 if answer.body["panelLayout"].is_object() => Ok(answer.body),
        401 | 403 => Err("It no longer accepts Illuminant. Remove it and add it again.".into()),
        _ => Err("This doesn’t look like a Nanoleaf controller".into()),
    }
}

pub fn identify(light: &NetLight) -> Res<(String, String)> {
    let info = info(light)?;
    let name = text(&info["name"]);
    Ok((if name.is_empty() { "Nanoleaf".into() } else { name }, text(&info["serialNo"])))
}

/// ID and place of everything that lights up, as seen from the front.
fn panels(info: &Value) -> Vec<(u16, (f32, f32))> {
    let turn = info["panelLayout"]["globalOrientation"]["value"].as_f64().unwrap_or(0.0).to_radians() as f32;
    let (sin, cos) = turn.sin_cos();
    let all = info["panelLayout"]["layout"]["positionData"].as_array().cloned().unwrap_or_default();
    all.iter()
        // Rhythm modules, controllers, connectors and power supplies are dark.
        .filter(|p| !matches!(p["shapeType"].as_u64(), Some(1 | 12 | 16 | 19 | 20)))
        .filter_map(|p| {
            let (x, y) = (p["x"].as_f64()? as f32, p["y"].as_f64()? as f32);
            let id = p["panelId"].as_u64().and_then(|i| u16::try_from(i).ok()).filter(|i| *i != 0)?;
            Some((id, (x * cos - y * sin, -(x * sin + y * cos))))
        })
        .collect()
}

struct Nanoleaf {
    light: NetLight,
    socket: UdpSocket,
    old: bool,
    ids: Vec<u16>,
    before: Value,
}

pub fn open(light: &NetLight) -> Res<(Device, Box<dyn Output>)> {
    let info = info(light)?;
    let panels = panels(&info);
    if panels.is_empty() {
        return Err("It has no panels connected".into());
    }
    let old = info["model"] == OLD;
    let (ids, spots): (Vec<_>, Vec<_>) = panels.into_iter().unzip();
    let version = if old { "v1" } else { "v2" };
    let start = json!({"write": {"command": "display", "animType": "extControl", "extControlVersion": version}});
    let answer = http("PUT", &url(light, &format!("{}/effects", light.token)), Some(&start))?;
    if answer.status / 100 != 2 {
        return Err(format!("It refused to be controlled (error {})", answer.status));
    }
    let port = answer.body["streamControlPort"].as_u64().unwrap_or(60222);
    let socket = udp(format!("{}:{port}", host(&light.address)))?;
    let state = json!({"on": {"value": true}, "brightness": {"value": 100}});
    http("PUT", &url(light, &format!("{}/state", light.token)), Some(&state))?;

    let about = About { kind: 11, vendor: "Nanoleaf", version: text(&info["firmwareVersion"]), zone: strip("Panels", ids.len()), spots };
    let before = json!({"state": info["state"], "effect": info["effects"]["select"]});
    Ok((device(light, about), Box::new(Nanoleaf { light: light.clone(), socket, old, ids, before })))
}

fn packet(old: bool, ids: &[u16], colors: &[Rgb]) -> Vec<u8> {
    let mut p = if old { vec![ids.len() as u8] } else { (ids.len() as u16).to_be_bytes().to_vec() };
    for (id, c) in ids.iter().zip(colors) {
        // Colour, unused white, and a fade of a tenth of a second
        if old {
            p.extend([*id as u8, 1, c.0, c.1, c.2, 0, 1]);
        } else {
            p.extend(id.to_be_bytes());
            p.extend([c.0, c.1, c.2, 0, 0, 1]);
        }
    }
    p
}

impl Output for Nanoleaf {
    fn send(&mut self, colors: &[Rgb]) -> Res<()> {
        push(&self.socket, &packet(self.old, &self.ids, colors))
    }
    fn fps(&self) -> f32 {
        // The documentation asks for no more than ten a second.
        10.0
    }
    fn check(&mut self) -> Res<()> {
        info(&self.light).map(|_| ())
    }
    fn close(&mut self) {
        let put = |path: &str, body: Value| {
            let _ = http("PUT", &url(&self.light, &format!("{}/{path}", self.light.token)), Some(&body));
        };
        let (state, effect) = (&self.before["state"], text(&self.before["effect"]));
        // Names with a star stand for plain colours and other programs.
        if !effect.is_empty() && !effect.starts_with('*') {
            put("effects", json!({"select": effect}));
        } else if state["colorMode"] == "ct" {
            put("state", json!({"ct": {"value": state["ct"]["value"]}}));
        } else {
            put("state", json!({"hue": {"value": state["hue"]["value"]}, "sat": {"value": state["sat"]["value"]}}));
        }
        put("state", json!({"brightness": {"value": state["brightness"]["value"]}}));
        put("state", json!({"on": {"value": state["on"]["value"]}}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_follow_both_versions() {
        let (ids, colors) = ([300, 7], [Rgb(1, 2, 3), Rgb(4, 5, 6)]);
        assert_eq!(packet(false, &ids, &colors), [0, 2, 1, 44, 1, 2, 3, 0, 0, 1, 0, 7, 4, 5, 6, 0, 0, 1]);
        assert_eq!(packet(true, &[7], &colors), [1, 7, 1, 1, 2, 3, 0, 1]);
    }

    #[test]
    fn panels_leave_out_the_controller() {
        let info = json!({"panelLayout": {"globalOrientation": {"value": 90}, "layout": {"positionData": [
            {"panelId": 5, "x": 100, "y": 0, "shapeType": 7},
            {"panelId": 0, "x": 0, "y": 0, "shapeType": 12},
            {"panelId": 9, "x": 0, "y": 0, "shapeType": 16}]}}});
        let p = panels(&info);
        assert_eq!((p.len(), p[0].0), (1, 5));
        // Turned a quarter to the left, right becomes up, which is negative here.
        assert!(p[0].1 .0.abs() < 0.01 && (p[0].1 .1 + 100.0).abs() < 0.01);
    }
}
