//! The settings window (PLAN P5): a native window (egui on winit), run as its own process by
//! `hillview --settings`, which the tray menu starts. It reads config.toml, lets the user search a
//! place, change weather/audio/display options and writes the file; the running wallpaper reloads
//! it within a second. Place search goes to Open-Meteo only when the Search button is pressed.

use crate::{common, live, settings};
use eframe::egui;
use hillview_core::config::Config;
use hillview_core::weather::Place;
use serde_json::json;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};

const GPUS: [(&str, &str); 2] = [("display", "모니터를 구동하는 GPU (선명, 보통 외장)"), ("low-power", "내장 GPU (부하 분산)")];
const SCALES: [(f32, &str); 4] = [(0.0, "자동"), (0.5, "50%"), (0.75, "75%"), (1.0, "100%")];
const FPS: [u32; 4] = [15, 24, 30, 60];
const OVERRIDES: [(&str, &str); 7] = [
    ("", "실제 날씨 사용"),
    ("clear", "맑음"),
    ("cloudy", "흐림"),
    ("fog", "안개"),
    ("rain", "비"),
    ("snow", "눈"),
    ("storm", "폭풍"),
];

struct SettingsApp {
    path: PathBuf,
    // location
    place_name: String,
    lat: f64,
    lon: f64,
    language: String,
    query: String,
    searching: Option<Receiver<Result<Vec<Place>, String>>>,
    results: Vec<Place>,
    picked: Option<usize>,
    // weather
    weather_on: bool,
    weather_override: String,
    // audio
    audio_on: bool,
    devices: Vec<String>,
    device: String,
    sensitivity: f64,
    day_reaction: f64,
    // display
    gpu: String,
    render_scale: f32,
    bloom: f64,
    fps: u32,
    wind: f64,
    seed: i64,
    status: (String, bool),
}

impl SettingsApp {
    fn load(path: PathBuf) -> SettingsApp {
        let (cfg, _) = common::load_config(Some(&path));
        let devices: Vec<String> = crate::audio::list_devices().into_iter().map(|(n, _, _)| n).collect();
        // The config holds part of a device name: show the device it picks.
        let mut device = cfg.audio.device.clone();
        if !device.is_empty() && !devices.contains(&device) {
            if let Some(hit) = devices.iter().find(|d| d.to_lowercase().contains(&device.to_lowercase())) {
                device = hit.clone();
            }
        }
        let query = if !cfg.location.name.is_empty() { cfg.location.name.split(',').next().unwrap_or("").to_string() } else { cfg.location.query.clone() };
        SettingsApp {
            path,
            place_name: cfg.location.name.clone(),
            lat: cfg.location.latitude,
            lon: cfg.location.longitude,
            language: cfg.location.language.clone(),
            query,
            searching: None,
            results: Vec::new(),
            picked: None,
            weather_on: cfg.weather.enabled,
            weather_override: cfg.weather.override_.clone(),
            audio_on: cfg.audio.enabled,
            devices,
            device,
            sensitivity: cfg.audio.sensitivity,
            day_reaction: cfg.audio.day_reaction,
            gpu: cfg.display.gpu.clone(),
            render_scale: cfg.display.render_scale,
            bloom: cfg.display.bloom as f64,
            fps: cfg.display.fps,
            wind: cfg.scene.wind,
            seed: cfg.scene.seed as i64,
            status: (String::new(), true),
        }
    }

    fn start_search(&mut self, ctx: &egui::Context) {
        let (q, lang) = (self.query.trim().to_string(), self.language.clone());
        if q.is_empty() {
            return;
        }
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(live::search_places(&q, &lang));
            ctx.request_repaint();
        });
        self.searching = Some(rx);
        self.status = ("검색 중…".into(), true);
    }

    fn save(&mut self) {
        let mut body = json!({
            "weather": { "enabled": self.weather_on, "override": self.weather_override },
            "audio": { "enabled": self.audio_on, "device": self.device, "sensitivity": self.sensitivity, "day_reaction": self.day_reaction },
            "display": { "gpu": self.gpu, "render_scale": self.render_scale, "bloom": self.bloom, "fps": self.fps },
            "scene": { "wind": self.wind, "seed": self.seed },
        });
        // A picked place is stored by its coordinates: a name search could land elsewhere next time.
        if let Some(p) = self.picked.and_then(|i| self.results.get(i)) {
            body["location"] = json!({ "query": "", "name": p.label(), "latitude": p.latitude, "longitude": p.longitude });
        }
        match settings::save(&self.path, &body) {
            Ok(()) => {
                if let Some(p) = self.picked.and_then(|i| self.results.get(i)).cloned() {
                    self.place_name = p.label();
                    self.lat = p.latitude;
                    self.lon = p.longitude;
                }
                self.picked = None;
                self.results.clear();
                self.status = ("저장했습니다. 배경화면에 곧 반영됩니다.".into(), true);
            }
            Err(e) => self.status = (format!("저장 실패: {e}"), false),
        }
    }
}

impl eframe::App for SettingsApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Some(rx) = &self.searching {
            if let Ok(r) = rx.try_recv() {
                self.searching = None;
                match r {
                    Ok(list) => {
                        self.status = (if list.is_empty() { "결과가 없습니다".into() } else { "목록에서 고르세요".into() }, !list.is_empty());
                        self.results = list;
                        self.picked = None;
                    }
                    Err(e) => self.status = (format!("검색 실패: {e}"), false),
                }
            }
        }

        egui::Panel::bottom("bar").show_inside(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("  저장하고 적용  ").clicked() {
                    self.save();
                }
                let color = if self.status.1 { egui::Color32::from_rgb(143, 209, 143) } else { egui::Color32::from_rgb(255, 139, 139) };
                ui.colored_label(color, &self.status.0);
            });
            ui.add_space(6.0);
        });

        egui::CentralPanel::default().show_inside(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_space(4.0);
                ui.heading("Hillview 설정");
                ui.weak(format!("설정 파일: {}", self.path.display()));
                ui.add_space(8.0);

                ui.group(|ui| {
                    ui.set_width(ui.available_width());
                    ui.strong("지역");
                    let cur = if self.place_name.is_empty() { "(직접 입력한 좌표)".to_string() } else { self.place_name.clone() };
                    ui.label(format!("현재: {cur}  ({:.3}, {:.3})", self.lat, self.lon));
                    ui.horizontal(|ui| {
                        let r = ui.add(egui::TextEdit::singleline(&mut self.query).hint_text("예: 원주시, Seoul, Tokyo").desired_width(280.0));
                        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        let busy = self.searching.is_some();
                        if (ui.add_enabled(!busy, egui::Button::new("검색")).clicked() || enter) && !busy {
                            self.start_search(&ctx);
                        }
                    });
                    for (i, p) in self.results.iter().enumerate() {
                        let text = format!("{}   ({:.2}, {:.2}  {})", p.label(), p.latitude, p.longitude, p.timezone);
                        if ui.selectable_label(self.picked == Some(i), text).clicked() {
                            self.picked = Some(i);
                            self.status = (format!("\"{}\" 선택됨 — 저장을 누르세요", p.label()), true);
                        }
                    }
                    ui.weak("검색하면 입력한 이름이 Open-Meteo(지오코딩 서비스)로 전송됩니다.");
                });

                ui.group(|ui| {
                    ui.set_width(ui.available_width());
                    ui.strong("날씨");
                    ui.checkbox(&mut self.weather_on, "실제 날씨 반영 (15분마다 위도/경도가 Open-Meteo로 전송됩니다)");
                    ui.horizontal(|ui| {
                        ui.label("날씨 고정");
                        let shown = OVERRIDES.iter().find(|(k, _)| *k == self.weather_override).map_or("실제 날씨 사용", |(_, v)| *v);
                        egui::ComboBox::from_id_salt("override").selected_text(shown).show_ui(ui, |ui| {
                            for (k, v) in OVERRIDES {
                                ui.selectable_value(&mut self.weather_override, k.to_string(), v);
                            }
                        });
                    });
                });

                ui.group(|ui| {
                    ui.set_width(ui.available_width());
                    ui.strong("소리 반응");
                    ui.checkbox(&mut self.audio_on, "사용");
                    ui.horizontal(|ui| {
                        ui.label("출력 장치");
                        let shown = if self.device.is_empty() { "기본 출력 장치".to_string() } else { self.device.clone() };
                        egui::ComboBox::from_id_salt("device").selected_text(shown).width(340.0).show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.device, String::new(), "기본 출력 장치");
                            for d in &self.devices {
                                ui.selectable_value(&mut self.device, d.clone(), d);
                            }
                        });
                    });
                    ui.add(egui::Slider::new(&mut self.sensitivity, 0.2..=3.0).text("민감도"));
                    ui.add(egui::Slider::new(&mut self.day_reaction, 0.0..=1.0).text("낮 반응 세기"));
                });

                ui.group(|ui| {
                    ui.set_width(ui.available_width());
                    ui.strong("화면");
                    ui.horizontal(|ui| {
                        ui.label("그리는 GPU");
                        let shown = GPUS.iter().find(|(k, _)| *k == self.gpu).map_or(self.gpu.as_str(), |(_, v)| *v);
                        egui::ComboBox::from_id_salt("gpu").selected_text(shown).width(300.0).show_ui(ui, |ui| {
                            for (k, v) in GPUS {
                                ui.selectable_value(&mut self.gpu, k.to_string(), v);
                            }
                        });
                    });
                    ui.horizontal(|ui| {
                        ui.label("해상도");
                        let shown = SCALES.iter().find(|(k, _)| (*k - self.render_scale).abs() < 0.01).map_or("직접 지정", |(_, v)| *v);
                        egui::ComboBox::from_id_salt("scale").selected_text(shown).show_ui(ui, |ui| {
                            for (k, v) in SCALES {
                                ui.selectable_value(&mut self.render_scale, k, v);
                            }
                        });
                        ui.label("최대 프레임");
                        egui::ComboBox::from_id_salt("fps").selected_text(self.fps.to_string()).show_ui(ui, |ui| {
                            for f in FPS {
                                ui.selectable_value(&mut self.fps, f, f.to_string());
                            }
                        });
                    });
                    ui.add(egui::Slider::new(&mut self.bloom, 0.0..=2.0).text("창문 불빛 번짐"));
                    ui.add(egui::Slider::new(&mut self.wind, -2.0..=3.0).text("구름 속도"));
                    ui.horizontal(|ui| {
                        ui.label("도시 모양 (시드)");
                        ui.add(egui::DragValue::new(&mut self.seed).range(0..=999_999_999));
                    });
                    ui.weak("GPU와 해상도는 저장하면 배경화면 창이 다시 만들어지며 적용됩니다.");
                });
            });
        });
    }
}

/// Opens the window and blocks until it is closed.
pub fn run(config: Option<PathBuf>) -> Result<(), String> {
    let path = config.or_else(common::default_config_path).ok_or("no config location")?;
    let _ = Config::default();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("Hillview 설정").with_inner_size([620.0, 760.0]).with_min_inner_size([480.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Hillview 설정",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            cc.egui_ctx.set_zoom_factor(1.15);
            Ok(Box::new(SettingsApp::load(path)))
        }),
    )
    .map_err(|e| e.to_string())
}
