//! Native proxy configuration UI shared by the login screen and Settings -> Proxy.

use crate::style::Theme;
use eframe::egui::{self, vec2, Button, Checkbox, Color32, Frame, Grid, RichText, Stroke, TextEdit, Ui};
use rc_proxy::{ProxyConfig, ProxyScheme, TestResult};
use std::sync::{Arc, Mutex};

pub struct ProxyUiState {
    pub login_open: bool,
    pub draft: ProxyConfig,
    pub port_text: String,
    pub timeout_text: String,
    pub show_password: bool,
    pub status_msg: Option<(String, bool)>,
    pub testing: Arc<Mutex<Option<Result<TestResult, String>>>>,
    pub test_in_flight: bool,
}

impl Default for ProxyUiState {
    fn default() -> Self {
        let cfg = rc_proxy::get();
        let port_text = cfg.port.to_string();
        let timeout_text = cfg.connect_timeout_ms.to_string();
        Self {
            login_open: false,
            draft: cfg,
            port_text,
            timeout_text,
            show_password: false,
            status_msg: None,
            testing: Arc::new(Mutex::new(None)),
            test_in_flight: false,
        }
    }
}

impl ProxyUiState {
    pub fn reload_from_runtime(&mut self) {
        let cfg = rc_proxy::get();
        self.port_text = cfg.port.to_string();
        self.timeout_text = cfg.connect_timeout_ms.to_string();
        self.draft = cfg;
    }

    fn sync_numbers(&mut self) -> Result<(), String> {
        let port: u16 = self
            .port_text
            .trim()
            .parse()
            .map_err(|_| "Port must be a number between 1 and 65535".to_owned())?;
        if port == 0 {
            return Err("Port must be between 1 and 65535".to_owned());
        }
        let timeout: u64 = self
            .timeout_text
            .trim()
            .parse()
            .map_err(|_| "Connect timeout must be a valid number (ms)".to_owned())?;
        self.draft.port = port;
        self.draft.connect_timeout_ms = timeout;
        self.draft.validate().map_err(str::to_owned)
    }

    /// Draws the proxy editor. Returns `true` when settings were saved and applied.
    pub fn draw(&mut self, ui: &mut Ui, ctx: &egui::Context, t: &Theme) -> bool {
        if self.test_in_flight {
            if let Ok(mut slot) = self.testing.lock() {
                if let Some(res) = slot.take() {
                    self.test_in_flight = false;
                    match res {
                        Ok(r) => {
                            let mut parts = Vec::new();
                            if r.tcp_ok {
                                parts.push(format!("TCP OK ({} ms)", r.tcp_ms.unwrap_or(0)));
                            } else {
                                parts.push(format!(
                                    "TCP failed: {}",
                                    r.tcp_error.as_deref().unwrap_or("unknown")
                                ));
                            }
                            match r.udp_ok {
                                Some(true) => parts.push("UDP ASSOCIATE OK".to_owned()),
                                Some(false) => parts.push(format!(
                                    "UDP failed: {}",
                                    r.udp_error.as_deref().unwrap_or("unknown")
                                )),
                                None => {}
                            }
                            let ok = r.tcp_ok && r.udp_ok.unwrap_or(true);
                            self.status_msg = Some((parts.join("  |  "), ok));
                        }
                        Err(e) => {
                            self.status_msg = Some((e, false));
                        }
                    }
                }
            }
        }

        let mut saved = false;
        Frame::none()
            .fill(t.bg_secondary)
            .stroke(Stroke::new(1.0_f32, t.bg_floating))
            .rounding(8.0)
            .inner_margin(16.0)
            .show(ui, |ui| {
                ui.label(
                    crate::style::bold("Proxy (SOCKS5 / HTTP)")
                        .size(18.0)
                        .color(t.header_primary),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Routes REST API, Gateway WebSocket, Voice/Go Live UDP (SOCKS5), media, and WebView2 through your proxy without DLL injectors.")
                        .size(13.0)
                        .color(t.text_muted),
                );
                ui.add_space(12.0);

                ui.checkbox(&mut self.draft.enabled, "Enable Proxy");
                ui.add_space(8.0);

                ui.horizontal(|ui| {
                    ui.label(RichText::new("Protocol:").color(t.header_secondary));
                    ui.selectable_value(&mut self.draft.scheme, ProxyScheme::Socks5, "SOCKS5 (TCP + UDP)");
                    ui.selectable_value(&mut self.draft.scheme, ProxyScheme::Http, "HTTP (TCP only)");
                });
                ui.add_space(8.0);

                Grid::new("proxy_fields_grid")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("Host").color(t.header_secondary));
                        ui.add(
                            TextEdit::singleline(&mut self.draft.host)
                                .desired_width(240.0)
                                .hint_text("127.0.0.1"),
                        );
                        ui.end_row();

                        ui.label(RichText::new("Port").color(t.header_secondary));
                        ui.add(
                            TextEdit::singleline(&mut self.port_text)
                                .desired_width(120.0)
                                .hint_text("20808"),
                        );
                        ui.end_row();

                        ui.label(RichText::new("Username (optional)").color(t.header_secondary));
                        ui.add(TextEdit::singleline(&mut self.draft.username).desired_width(240.0));
                        ui.end_row();

                        ui.label(RichText::new("Password (optional)").color(t.header_secondary));
                        ui.horizontal(|ui| {
                            ui.add(
                                TextEdit::singleline(&mut self.draft.password)
                                    .password(!self.show_password)
                                    .desired_width(200.0),
                            );
                            if ui
                                .button(if self.show_password { "Hide" } else { "Show" })
                                .clicked()
                            {
                                self.show_password = !self.show_password;
                            }
                        });
                        ui.end_row();

                        ui.label(RichText::new("Connect timeout (ms)").color(t.header_secondary));
                        ui.add(
                            TextEdit::singleline(&mut self.timeout_text)
                                .desired_width(120.0)
                                .hint_text("5000"),
                        );
                        ui.end_row();
                    });

                ui.add_space(8.0);
                ui.add(Checkbox::new(
                    &mut self.draft.fallback_to_direct,
                    "Fallback to direct connection if proxy is unreachable (Zapret / direct route)",
                ));

                if let Some((msg, ok)) = &self.status_msg {
                    ui.add_space(10.0);
                    let color = if *ok {
                        Color32::from_rgb(0x3b, 0xa5, 0x5d)
                    } else {
                        t.danger
                    };
                    ui.label(RichText::new(msg).size(13.0).color(color));
                }

                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    let test_btn = Button::new(
                        RichText::new(if self.test_in_flight {
                            "Testing..."
                        } else {
                            "Test Connection"
                        })
                        .color(t.text_normal),
                    )
                    .min_size(vec2(130.0, 32.0));
                    if ui.add_enabled(!self.test_in_flight, test_btn).clicked() {
                        match self.sync_numbers() {
                            Ok(()) => {
                                let cfg = self.draft.clone();
                                let slot = Arc::clone(&self.testing);
                                let ctx_bg = ctx.clone();
                                self.test_in_flight = true;
                                self.status_msg = Some(("Testing TCP + UDP...".to_owned(), true));
                                std::thread::Builder::new()
                                    .name("rustcord-proxy-test".into())
                                    .spawn(move || {
                                        let out = match tokio::runtime::Builder::new_current_thread()
                                            .enable_all()
                                            .build()
                                        {
                                            Ok(rt) => Ok(rt.block_on(rc_proxy::test_connection(&cfg))),
                                            Err(e) => Err(e.to_string()),
                                        };
                                        if let Ok(mut guard) = slot.lock() {
                                            *guard = Some(out);
                                        }
                                        ctx_bg.request_repaint();
                                    })
                                    .ok();
                            }
                            Err(e) => {
                                self.status_msg = Some((e, false));
                            }
                        }
                    }

                    let save_btn = Button::new(
                        RichText::new("Save & Apply").color(Color32::WHITE),
                    )
                    .fill(t.accent)
                    .min_size(vec2(130.0, 32.0));
                    if ui.add(save_btn).clicked() {
                        match self.sync_numbers().and_then(|()| crate::proxy_store::save(&self.draft)) {
                            Ok(()) => {
                                self.status_msg = Some((
                                    format!("Saved & applied ({})", self.draft.summary()),
                                    true,
                                ));
                                saved = true;
                            }
                            Err(e) => {
                                self.status_msg = Some((e, false));
                            }
                        }
                    }
                });
            });
        saved
    }
}
