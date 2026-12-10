use serde::Serialize;

#[cfg(windows)]
use crate::utils::process_windows::silent_cmd;
#[cfg(not(windows))]
use std::process::Command;

#[cfg(windows)]
fn powercfg_cmd() -> std::process::Command {
    silent_cmd("powercfg")
}

#[cfg(not(windows))]
fn powercfg_cmd() -> std::process::Command {
    Command::new("powercfg")
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PowerPlanInfo {
    pub guid: String,
    pub name: String,
    pub active: bool,
}

fn parse_power_plan_line(line: &str) -> Option<PowerPlanInfo> {
    let trimmed = line.trim();
    let guid_marker = if trimmed.contains("Power Scheme GUID:") {
        "Power Scheme GUID:"
    } else if trimmed.contains("GUID do Esquema de Energia:") {
        "GUID do Esquema de Energia:"
    } else {
        return None;
    };

    let active = trimmed.starts_with('*') || trimmed.ends_with('*');
    let content = trimmed
        .trim_start_matches('*')
        .trim()
        .trim_end_matches('*')
        .trim();
    let rest = content.split_once(guid_marker).map(|(_, r)| r.trim())?;
    let (guid, name) = if let Some(paren) = rest.find('(') {
        let g = rest[..paren].trim().to_string();
        let n = rest[paren + 1..]
            .trim_end_matches('*')
            .trim_end_matches(')')
            .trim()
            .to_string();
        (g, n)
    } else {
        (rest.to_string(), rest.to_string())
    };

    if guid.is_empty() {
        return None;
    }

    Some(PowerPlanInfo { guid, name, active })
}

pub fn list_power_plans() -> Vec<PowerPlanInfo> {
    let output = match powercfg_cmd().arg("/list").output() {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).to_string(),
        _ => return vec![],
    };

    output.lines().filter_map(parse_power_plan_line).collect()
}

pub fn get_active_power_plan() -> Option<PowerPlanInfo> {
    list_power_plans().into_iter().find(|p| p.active)
}

pub fn set_active_power_plan(guid: &str) -> Result<(), String> {
    let guid = guid.trim();
    if guid.is_empty() || guid.len() > 64 {
        return Err("GUID inválido".into());
    }
    if !guid.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return Err("GUID inválido".into());
    }

    let output = powercfg_cmd()
        .args(["-setactive", guid])
        .output()
        .map_err(|e| e.to_string())?;

    if output.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&output.stderr);
        Err(if err.trim().is_empty() {
            "Falha ao alterar plano de energia".into()
        } else {
            err.trim().to_string()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_english_power_plan_line() {
        let plan = parse_power_plan_line(
            "* Power Scheme GUID: 381b4222-f694-41f0-9685-ff5bb260df2e  (Balanced)",
        )
        .unwrap();
        assert!(plan.active);
        assert_eq!(plan.guid, "381b4222-f694-41f0-9685-ff5bb260df2e");
        assert_eq!(plan.name, "Balanced");
    }

    #[test]
    fn parses_portuguese_power_plan_line_with_trailing_star() {
        let plan = parse_power_plan_line(
            "GUID do Esquema de Energia: 33333333-3333-3333-3333-333333333333  (NextBoost Ultimate Performance) *",
        )
        .unwrap();
        assert!(plan.active);
        assert_eq!(plan.guid, "33333333-3333-3333-3333-333333333333");
        assert_eq!(plan.name, "NextBoost Ultimate Performance");
    }
}
