use crate::utils::process_windows::silent_cmd;

pub fn ping() -> String {
    const HOST: &str = "1.1.1.1";
    match silent_cmd("ping.exe")
        .args(["-n", "1", "-w", "1500", HOST])
        .output()
    {
        Ok(output) if output.status.success() => {
            parse_ping_ms(&String::from_utf8_lossy(&output.stdout))
                .map(|ms| format!("Ping para {HOST}: {ms} ms"))
                .unwrap_or_else(|| format!("Sem medida de latência para {HOST}."))
        }
        _ => format!("Sem resposta de {HOST}."),
    }
}

fn parse_ping_ms(text: &str) -> Option<u32> {
    let lower = text.to_lowercase();

    if lower.contains("<1ms")
        || lower.contains("< 1 ms")
        || lower.contains("tempo<1")
        || lower.contains("time<1")
    {
        return Some(1);
    }

    for marker in ["tempo=", "time="] {
        if let Some(pos) = lower.find(marker) {
            if let Some(ms) = parse_digits_before_ms(&lower[pos + marker.len()..]) {
                return Some(ms);
            }
        }
    }

    for line in lower.lines() {
        if line.contains("média") || line.contains("average") {
            if let Some(pos) = line.find('=') {
                if let Some(ms) = parse_digits_before_ms(&line[pos + 1..]) {
                    return Some(ms);
                }
            }
        }
    }

    None
}

fn parse_digits_before_ms(s: &str) -> Option<u32> {
    let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_portuguese_ping() {
        let s = "Resposta de 1.1.1.1: bytes=32 tempo=14ms TTL=56";
        assert_eq!(parse_ping_ms(s), Some(14));
    }

    #[test]
    fn parses_sub_ms() {
        assert_eq!(parse_ping_ms("tempo<1ms"), Some(1));
    }

    #[test]
    fn parses_english_ping() {
        let s = "Reply from 8.8.8.8: bytes=32 time=22ms TTL=118";
        assert_eq!(parse_ping_ms(s), Some(22));
    }
}
