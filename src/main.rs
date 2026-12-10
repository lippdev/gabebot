#![cfg_attr(windows, windows_subsystem = "windows")]

use rune::{
    AppSpec, Cx, El, TextEdit, Tx, WindowOptions, WindowSpec, col, row, text, text_input, tok,
};
use sysinfo::System;
#[allow(dead_code)]
mod bios;
#[allow(dead_code)]
mod gpu;
#[allow(dead_code)]
mod monitor;
mod network;
#[allow(dead_code)]
mod power_plan;

mod utils {
    pub mod process_windows {
        pub fn silent_cmd(program: &str) -> std::process::Command {
            let mut cmd = std::process::Command::new(program);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x08000000);
            }
            cmd
        }
        pub fn hidden_powershell(script: &str) -> std::io::Result<std::process::Output> {
            silent_cmd("powershell")
                .args(["-NoProfile", "-NonInteractive", "-Command", script])
                .output()
        }
    }
}

const WIDTH: f32 = 380.0;
const CLOSED: f32 = 36.0;
const OPEN: f32 = 420.0;

#[derive(Clone, Copy)]
enum Request {
    Hardware,
    Bios,
    Power,
    Memory,
    Gaming,
    Network,
}

impl Request {
    fn reply(self) -> String {
        match self {
            Self::Hardware => {
                let hw = monitor::get_hardware_info();
                format!(
                    "{}\n{}\nRAM {} · CPU {:.0}%\nDisco livre {}",
                    hw.cpu, hw.gpu, hw.ram, hw.cpu_load, hw.storage_free
                )
            }
            Self::Bios => {
                let info = bios::get_bios_info();
                format!(
                    "{} {}\nBIOS {} · {}",
                    info.board_manufacturer,
                    info.board_product,
                    info.bios_version,
                    info.bios_release_date
                )
            }
            Self::Power => power_plan::get_active_power_plan()
                .map(|plan| plan.name)
                .unwrap_or_else(|| "Plano de energia indisponível.".into()),
            Self::Memory => {
                let mut system = System::new();
                system.refresh_memory();
                let gib = 1_073_741_824.0;
                if system.total_memory() == 0 {
                    return "Não consegui ler a memória do sistema.".into();
                }
                format!(
                    "{:.1} GiB disponíveis de {:.1} GiB de RAM.",
                    system.available_memory() as f64 / gib,
                    system.total_memory() as f64 / gib
                )
            }
            Self::Gaming => {
                let stats = monitor::get_realtime_stats();
                format!("CPU {:.0}% · GPU {}%", stats.cpu.load, stats.gpu.load)
            }
            Self::Network => network::ping(),
        }
    }

    fn parse(input: &str) -> Option<Self> {
        let words: Vec<String> = input
            .split(|c: char| !c.is_alphanumeric())
            .map(str::to_lowercase)
            .collect();
        if words.iter().any(|w| w == "bios") {
            return Some(Self::Bios);
        }
        if words.iter().any(|w| w == "energia") {
            return Some(Self::Power);
        }
        if words
            .iter()
            .any(|w| matches!(w.as_str(), "hardware" | "gpu" | "cpu"))
        {
            return Some(Self::Hardware);
        }
        if words
            .iter()
            .any(|w| matches!(w.as_str(), "ram" | "memória" | "memoria"))
        {
            Some(Self::Memory)
        } else if words.iter().any(|w| {
            matches!(
                w.as_str(),
                "desempenho" | "jogar" | "jogo" | "jogos" | "gaming"
            )
        }) {
            Some(Self::Gaming)
        } else if words
            .iter()
            .any(|w| matches!(w.as_str(), "rede" | "internet" | "ping"))
        {
            Some(Self::Network)
        } else {
            None
        }
    }
}

struct State {
    open: bool,
    query: TextEdit,
    result: String,
}

fn button(label: &'static str) -> El {
    let theme = tok::theme(true);
    row()
        .role("button")
        .label(label)
        .focusable(true)
        .padding(6.0)
        .radius(7.0)
        .fill(theme.control_off)
        .child(text(label).color(theme.text))
}

fn submit(s: &mut State, _: &mut Tx) {
    s.result = Request::parse(&s.query.text)
        .map(Request::reply)
        .unwrap_or_else(|| {
            "Pergunte sobre memória, hardware, BIOS, energia, desempenho ou ping.".into()
        });
}

fn view(s: &State, _: &mut Cx<State>) -> El {
    let theme = tok::theme(true);
    let panel = col().w_full().h_full().radius(14.0).fill(theme.bg);
    if !s.open {
        return panel
            .center()
            .child(button("GabeBot  ·  Abrir assistente").on_press(
                |s: &mut State, tx: &mut Tx| {
                    s.open = true;
                    tx.resize_window((WIDTH, OPEN));
                },
            ));
    }
    let mut actions = row().gap(6.0);
    for (label, request) in [
        ("Memória", Request::Memory),
        ("Desempenho", Request::Gaming),
        ("Ping", Request::Network),
    ] {
        actions =
            actions.child(button(label).on_press(move |s: &mut State| s.result = request.reply()));
    }
    panel
        .padding(16.0)
        .gap(10.0)
        .child(
            row()
                .gap(8.0)
                .child(text("GabeBot").grow(1.0).color(theme.text))
                .child(button("Recolher").on_press(|s: &mut State, tx: &mut Tx| {
                    s.open = false;
                    tx.resize_window((WIDTH, CLOSED));
                }))
                .child(button("Sair").on_press(|_: &mut State, tx: &mut Tx| tx.quit())),
        )
        .child(
            text("Como posso ajudar?")
                .font(tok::type_::TITLE)
                .color(theme.text),
        )
        .child(
            row()
                .gap(6.0)
                .child(
                    text_input(&s.query, tok::type_::BODY)
                        .key("request")
                        .label("Pedido")
                        .single_line()
                        .grow(1.0)
                        .placeholder("Quanto de RAM tenho livre?", theme.text_secondary)
                        .color(theme.text)
                        .on_edit(|s: &mut State| &mut s.query)
                        .on_submit(submit),
                )
                .child(button("Enviar").on_press(submit)),
        )
        .child(actions)
        .child(
            row()
                .gap(6.0)
                .child(
                    button("Hardware")
                        .on_press(|s: &mut State| s.result = Request::Hardware.reply()),
                )
                .child(button("BIOS").on_press(|s: &mut State| s.result = Request::Bios.reply()))
                .child(
                    button("Energia").on_press(|s: &mut State| s.result = Request::Power.reply()),
                ),
        )
        .child(text(s.result.clone()).color(theme.text_secondary))
}

fn main() {
    monitor::start_background_monitor();
    rune::run_windows(|displays| {
        let app = AppSpec::new(
            "GabeBot",
            (WIDTH, CLOSED),
            || State {
                open: false,
                query: TextEdit::new(""),
                result: String::new(),
            },
            view,
        );
        let mut options = WindowOptions::default()
            .borderless(true)
            .transparent(true)
            .always_on_top(true)
            .min_size((WIDTH, CLOSED))
            .resizable(false);
        if let Some(d) = displays.iter().find(|d| d.primary).or(displays.first()) {
            let width = (f64::from(WIDTH) * d.scale).round() as i32;
            options =
                options.position((d.position.0 + (d.size.0 as i32 - width) / 2, d.position.1));
        }
        vec![WindowSpec::new("notch", app).options(options)]
    });
}
