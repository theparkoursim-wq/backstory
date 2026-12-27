//! The window: an airmail letter. The question is the address, the answer is
//! the letter, and the facts it rests on are the stamps.

use backstory::{
    check::Verdict,
    claude::{self, Claude},
    desk::{Desk, State, Turn},
    profile::{Fact, Profile},
    Answerer, Result,
};
use cordboard::{
    engine::{self, Board, Who},
    fetch, live,
};
use eframe::egui::{
    self,
    text::{LayoutJob, TextFormat},
    vec2, Align2, Color32, FontFamily, FontId, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui,
};
use std::{
    path::{Path, PathBuf},
    sync::{atomic::Ordering::Relaxed, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

const PAPER: Color32 = Color32::from_rgb(0xF8, 0xDD, 0xDF);
const STAMP: Color32 = Color32::from_rgb(0xFF, 0xF8, 0xF4);
const INK: Color32 = Color32::from_rgb(0x20, 0x2A, 0x5E);
const FADED: Color32 = Color32::from_rgb(0x6B, 0x55, 0x74);
const RED: Color32 = Color32::from_rgb(0xBE, 0x1B, 0x2C);
const BLUE: Color32 = Color32::from_rgb(0x2B, 0x4B, 0xB0);
/// Width of the striped edge.
const EDGE: f32 = 13.0;

enum Call {
    None,
    Live(#[allow(dead_code)] live::Call), // ends when dropped
    Practice(Vec<thread::JoinHandle<()>>),
}

/// The step it is on, and how it ended: empty when it went well.
type Download = (String, Option<String>);

struct App {
    desk: Option<Desk>,
    board: Arc<Board>,
    call: Call,
    heard: usize,
    /// The turn on screen, or the newest.
    shown: Option<usize>,
    typed: String,
    devices: live::Devices,
    looked: Instant,
    microphone: Option<String>,
    interviewer: Option<String>,
    models: Option<fetch::Files>,
    download: Option<Arc<Mutex<Download>>>,
    practice: Option<[Vec<f32>; 2]>,
    problem: Option<String>,
}

pub fn open(me: Option<&str>, practice: Option<[Vec<f32>; 2]>) -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([860.0, 700.0])
            .with_min_inner_size([620.0, 560.0])
            .with_title("Backstory"),
        ..Default::default()
    };
    let me = me.map(PathBuf::from);
    eframe::run_native("backstory", options, Box::new(move |cc| Ok(Box::new(App::new(&cc.egui_ctx, me, practice))))).map_err(|e| e.to_string().into())
}

fn form(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}
fn letter(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("letter".into()))
}

impl App {
    fn new(ctx: &egui::Context, me: Option<PathBuf>, practice: Option<[Vec<f32>; 2]>) -> App {
        let mut fonts = egui::FontDefinitions::default();
        for (name, data) in [
            ("form", &include_bytes!("../assets/form.ttf")[..]),
            ("letter", include_bytes!("../assets/answer.ttf")),
        ] {
            fonts.font_data.insert(name.into(), Arc::new(egui::FontData::from_static(data)));
        }
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "form".into());
        fonts.families.insert(FontFamily::Name("letter".into()), vec!["letter".into(), "form".into()]);
        ctx.set_fonts(fonts);
        ctx.set_theme(egui::Theme::Light);
        ctx.all_styles_mut(|s| {
            s.text_styles.iter_mut().for_each(|(_, f)| f.size = 16.0);
            s.spacing.button_padding = vec2(13.0, 6.0);
            s.spacing.interact_size.y = 34.0;
            let v = &mut s.visuals;
            v.override_text_color = Some(INK);
            (v.panel_fill, v.window_fill, v.extreme_bg_color) = (PAPER, STAMP, STAMP);
            v.selection.bg_fill = Color32::from_rgb(0xD5, 0xDC, 0xF6);
            v.selection.stroke = Stroke::new(1.5, BLUE);
            for (w, line) in [
                (&mut v.widgets.inactive, 1.0),
                (&mut v.widgets.hovered, 2.0),
                (&mut v.widgets.active, 2.0),
                (&mut v.widgets.open, 2.0),
            ] {
                w.weak_bg_fill = STAMP;
                w.bg_fill = STAMP;
                w.bg_stroke = Stroke::new(line, BLUE);
                w.corner_radius = 2.into();
                w.expansion = 0.0;
            }
        });
        let board = Arc::new(Board::default());
        board.clean.store(true, Relaxed);
        board.clean_customer.store(true, Relaxed);
        let mut app = App {
            desk: None,
            board,
            call: Call::None,
            heard: 0,
            shown: None,
            typed: String::new(),
            devices: live::devices(),
            looked: Instant::now(),
            microphone: None,
            interviewer: None,
            models: fetch::ready_to_listen(),
            download: None,
            practice,
            problem: None,
        };
        if let Some(me) = me {
            app.read(&me);
        }
        app
    }

    fn read(&mut self, me: &Path) {
        let start = |told: &str| Ok(Box::new(Claude::start(told)?) as Box<dyn Answerer>);
        match Profile::read(me).and_then(|p| Desk::open(p, start)) {
            Ok(desk) => (self.desk, self.shown, self.problem) = (Some(desk), None, None),
            Err(e) => self.problem = Some(e.to_string()),
        }
    }

    fn start(&mut self) {
        let Some(files) = &self.models else { return };
        let old = std::mem::take(&mut self.board);
        self.board.clean.store(old.clean.load(Relaxed), Relaxed);
        self.board.clean_customer.store(old.clean_customer.load(Relaxed), Relaxed);
        (self.heard, self.problem) = (0, None);
        let started = match &self.practice {
            Some([you, them]) => {
                let ((you, a), (them, b)) = (engine::play(&self.board, you.clone()), engine::play(&self.board, them.clone()));
                engine::start(&self.board, files, you, None, Some(them)).map(|mut threads| {
                    threads.extend([a, b]);
                    Call::Practice(threads)
                })
            }
            None => {
                let choice = live::Choice {
                    microphone: self.microphone.clone(),
                    cable: None,
                    customer: self.interviewer.clone(),
                };
                live::start(&self.board, files, &choice).map(Call::Live)
            }
        };
        match started {
            Ok(call) => self.call = call,
            Err(e) => self.problem = Some(e.to_string()),
        }
    }

    fn end(&mut self) {
        self.board.stop.store(true, Relaxed);
        if let Call::Practice(threads) = std::mem::replace(&mut self.call, Call::None) {
            threads.into_iter().for_each(|t| drop(t.join()));
        }
        self.board.lines.lock().unwrap().iter_mut().for_each(|l| l.finished = true);
    }

    /// Gives finished lines to the desk, in order.
    fn listen(&mut self) {
        let Some(desk) = &mut self.desk else { return };
        let lines = self.board.lines.lock().unwrap();
        while let Some(line) = lines.get(self.heard).filter(|l| l.finished) {
            match line.who {
                Who::Customer => desk.heard(&line.text),
                // "Yes" or "mhm" does not end the interviewer's question.
                Who::You if line.text.split(' ').count() > 3 => desk.answered(),
                Who::You => {}
            }
            self.heard += 1;
        }
    }

    fn head(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let Some(desk) = &self.desk else { return };
            let who = if desk.profile.name.is_empty() { "you" } else { &desk.profile.name };
            ui.label(RichText::new(format!("Notes for {who}")).size(19.0));
            ui.label(RichText::new(format!("{} facts", desk.profile.facts.len())).color(FADED));
            let count = desk.turns().len();
            let link = desk.profile.link.clone();
            let at = self.shown.unwrap_or(count.saturating_sub(1));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Other facts").on_hover_text("Open another .me file").clicked() {
                    self.choose();
                }
                if link.starts_with("https://") {
                    ui.hyperlink_to("Your link", link);
                }
                if count > 1 {
                    if ui.add_enabled(at + 1 < count, egui::Button::new("Next")).clicked() {
                        self.shown = Some(at + 1).filter(|n| n + 1 < count);
                    }
                    ui.label(RichText::new(format!("{} of {count}", at + 1)).color(FADED));
                    if ui.add_enabled(at > 0, egui::Button::new("Previous")).clicked() {
                        self.shown = Some(at - 1);
                    }
                }
            });
        });
    }

    fn choose(&mut self) {
        if let Some(file) = rfd::FileDialog::new().add_filter("Facts", &["me"]).pick_file() {
            self.read(&file);
        }
    }

    fn sheet(&mut self, ui: &mut Ui) {
        let turn = self.desk.as_ref().and_then(|d| {
            let turns = d.turns();
            self.shown.and_then(|n| turns.get(n)).or(turns.last()).cloned()
        });
        match turn {
            Some(turn) => self.turn(ui, &turn),
            None if self.desk.is_some() => {
                ui.add_space(26.0);
                ui.label(RichText::new("When the interviewer asks something, your notes appear here.").font(letter(27.0)));
                ui.add_space(6.0);
                ui.label(RichText::new("You can also type a question below, to practice.").color(FADED));
            }
            None => {
                ui.add_space(26.0);
                ui.label(RichText::new("Start with what you have really done.").font(letter(34.0)));
                ui.add_space(8.0);
                let text = "Write your facts in a .me file, one per line: jobs, numbers, problems you solved, mistakes you fixed. Every note you get will come from that file.";
                ui.add(egui::Label::new(RichText::new(text).size(18.0)).wrap());
                ui.add_space(14.0);
                if ui.add(main_button("Open a .me file")).clicked() {
                    self.choose();
                }
                ui.add_space(10.0);
                ui.hyperlink_to(
                    "See an example file",
                    "https://github.com/theparkoursim-wq/backstory/blob/main/examples/mara/work.me",
                );
            }
        }
    }

    fn turn(&self, ui: &mut Ui, turn: &Turn) {
        ui.add_space(8.0);
        ui.label(RichText::new("They asked").color(FADED));
        ui.add(egui::Label::new(RichText::new(&turn.question).size(19.0)).wrap());
        // The line an address is written on.
        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 13.0), Sense::hover());
        ui.painter().hline(line.x_range(), line.center().y, Stroke::new(1.0, BLUE));

        let answer = &turn.answer;
        if let State::Failed(why) = &turn.state {
            ui.label(RichText::new(format!("No notes this time. {why}")).size(17.0).color(RED));
            ui.label("These facts of yours fit best:");
        } else if answer.nothing_asked {
            ui.label(RichText::new("That did not need an answer.").size(18.0).color(FADED));
        } else if answer.no_fact {
            ui.label(
                RichText::new("Your file has no fact for this. Say so, and offer the closest thing you have done.")
                    .size(17.0)
                    .color(RED),
            );
        } else if answer.sentences.is_empty() {
            ui.label(RichText::new("Writing. These facts of yours fit best:").size(17.0).color(FADED));
        }
        for sentence in &answer.sentences {
            ui.add_space(7.0);
            let mut job = LayoutJob::default();
            let missing: &[String] = if let Verdict::Missing(words) = &sentence.verdict { words } else { &[] };
            for (i, word) in sentence.text.split(' ').enumerate() {
                let bare = word.trim_matches(|c: char| !(c.is_alphanumeric() || c == '%'));
                let bad = missing.iter().any(|m| m == bare);
                let format = TextFormat {
                    font_id: letter(28.0),
                    color: if bad { RED } else { INK },
                    underline: if bad { Stroke::new(2.0, RED) } else { Stroke::NONE },
                    ..Default::default()
                };
                // A real space, so lines break between words.
                if i > 0 {
                    job.append(
                        " ",
                        0.0,
                        TextFormat {
                            underline: Stroke::NONE,
                            ..format.clone()
                        },
                    );
                }
                job.append(word, 0.0, format);
            }
            job.wrap.max_width = ui.available_width();
            ui.label(job);
            let done = turn.state == State::Done;
            match &sentence.verdict {
                Verdict::Missing(words) => {
                    ui.label(RichText::new(format!("Not in your facts: {}. Leave it out unless it is true.", words.join(", "))).color(RED));
                }
                Verdict::Unsourced if done => {
                    ui.label(RichText::new("Not from your file. Say it only if it is true.").color(FADED));
                }
                _ => {}
            }
        }
        ui.add_space(16.0);
        let mut facts: Vec<Fact> = vec![];
        let desk = self.desk.as_ref().map(|d| d.profile.facts.as_slice()).unwrap_or_default();
        for n in answer.sentences.iter().flat_map(|s| &s.facts) {
            if let Some(f) = desk.iter().chain(&turn.proof).find(|f| f.number == *n && !facts.contains(f)) {
                facts.push(f.clone());
            }
        }
        if facts.is_empty() && !answer.nothing_asked {
            facts = turn.near.clone();
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(14.0, 14.0);
            facts.iter().take(6).for_each(|f| stamp(ui, f));
        });
        ui.add_space(8.0);
    }

    fn foot(&mut self, ui: &mut Ui) {
        ui.add_space(8.0);
        let live = !matches!(self.call, Call::None);
        if live {
            let lines = self.board.lines.lock().unwrap();
            for line in lines.iter().rev().take(2).collect::<Vec<_>>().into_iter().rev() {
                ui.horizontal(|ui| {
                    let you = line.who == Who::You;
                    let (name, _) = ui.allocate_exact_size(vec2(78.0, 22.0), Sense::hover());
                    let (who, color) = if you { ("You", RED) } else { ("Interviewer", BLUE) };
                    ui.painter().text(name.left_center(), Align2::LEFT_CENTER, who, form(16.0), color);
                    ui.add(egui::Label::new(RichText::new(&line.text).color(if line.finished { INK } else { FADED })).truncate());
                });
            }
            if lines.is_empty() {
                ui.label(RichText::new("Listening. English only.").color(FADED));
            }
        }
        if self.desk.is_none() {
            if let Some(problem) = &self.problem {
                ui.label(RichText::new(problem).color(RED));
            }
            return;
        }
        ui.horizontal(|ui| {
            let ask = egui::Button::new("Ask");
            let width = ui.available_width() - 64.0;
            let field = egui::TextEdit::singleline(&mut self.typed)
                .hint_text("Type a question to practice")
                .desired_width(width)
                .margin(vec2(10.0, 7.0));
            let field = ui.add(field);
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.add(ask).clicked() || enter) && !self.typed.trim().is_empty() {
                if let Some(desk) = &mut self.desk {
                    desk.answered();
                    desk.ask(&self.typed);
                }
                self.typed.clear();
                self.shown = None;
                field.request_focus();
            }
        });
        ui.add_space(4.0);
        if !live && self.practice.is_none() && self.models.is_some() {
            ui.horizontal_wrapped(|ui| {
                pick(ui, "Your microphone", &mut self.microphone, &self.devices.microphones, "The usual one");
                let heard = if cfg!(windows) { &self.devices.speakers } else { &self.devices.microphones };
                pick(ui, "Where you hear the interviewer", &mut self.interviewer, heard, "Choose your headphones");
            });
        }
        ui.horizontal_wrapped(|ui| {
            if let Some(d) = &self.download {
                ui.add(egui::Spinner::new().color(BLUE));
                ui.label(&d.lock().unwrap().0);
            } else if self.models.is_none() {
                if ui.add(main_button("Download live captions")).clicked() {
                    self.fetch(ui.ctx().clone());
                }
                ui.label(RichText::new("185 MB, only this time. Typing works without it.").color(FADED));
            } else if live {
                if ui.add(main_button("Stop listening")).clicked() {
                    self.end();
                }
            } else {
                let ready = self.practice.is_some() || self.interviewer.is_some();
                if ui.add_enabled(ready, main_button("Listen to the interview")).clicked() {
                    self.start();
                }
            }
            if self.models.is_some() {
                let mut both = self.board.clean_customer.load(Relaxed);
                if ui.checkbox(&mut both, "Remove background noise").changed() {
                    self.board.clean.store(both, Relaxed);
                    self.board.clean_customer.store(both, Relaxed);
                }
            }
            if let Some(problem) = &self.problem {
                ui.label(RichText::new(problem).color(RED));
            } else if claude::find().is_none() {
                ui.hyperlink_to("Install Claude Code to get notes", "https://code.claude.com/docs/en/setup");
            }
        });
    }

    fn fetch(&mut self, ctx: egui::Context) {
        let shared = Arc::new(Mutex::new(Download::default()));
        self.download = Some(shared.clone());
        thread::spawn(move || {
            let result = fetch::get_to_listen(|step| {
                shared.lock().unwrap().0 = step;
                ctx.request_repaint();
            });
            shared.lock().unwrap().1 = Some(result.err().map_or(String::new(), |e| e.to_string()));
            ctx.request_repaint();
        });
    }
}

fn main_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).size(17.0).color(STAMP))
        .fill(BLUE)
        .min_size(vec2(0.0, 38.0))
}

fn pick(ui: &mut Ui, title: &str, chosen: &mut Option<String>, names: &[String], none: &str) {
    ui.vertical(|ui| {
        ui.label(RichText::new(title).size(15.0).color(FADED));
        egui::ComboBox::from_id_salt(title)
            .width(250.0)
            .truncate()
            .selected_text(chosen.as_deref().unwrap_or(none))
            .show_ui(ui, |ui| {
                ui.selectable_value(chosen, None, none);
                for name in names {
                    ui.selectable_value(chosen, Some(name.clone()), name);
                }
            });
    });
}

/// A fact as a postage stamp, with its perforated edge.
fn stamp(ui: &mut Ui, fact: &Fact) {
    let text = ui.painter().layout(fact.text.clone(), form(15.0), INK, 208.0);
    let about = ui.painter().layout(fact.about.clone(), form(13.0), FADED, 208.0);
    let size = vec2(240.0, (text.size().y + about.size().y + 52.0).max(110.0));
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect_filled(area, 0.0, STAMP);
    let holes = |from: Pos2, to: Pos2| {
        let n = ((to - from).length() / 10.0).round();
        (0..=n as usize).for_each(|i| {
            p.circle_filled(from + (to - from) * (i as f32 / n), 3.0, PAPER);
        });
    };
    holes(area.left_top(), area.right_top());
    holes(area.left_bottom(), area.right_bottom());
    holes(area.left_top(), area.left_bottom());
    holes(area.right_top(), area.right_bottom());
    let inside = area.shrink(14.0);
    // Project facts have long numbers that mean nothing to a person.
    let number = if fact.number < 1000 { fact.number.to_string() } else { "Project".into() };
    p.text(inside.left_top() - vec2(0.0, 4.0), Align2::LEFT_TOP, number, letter(24.0), RED);
    p.galley(inside.left_top() + vec2(0.0, 25.0), text.clone(), INK);
    p.galley(inside.left_top() + vec2(0.0, 28.0 + text.size().y), about, FADED);
}

/// The red and blue edge of an airmail envelope.
fn edge(ui: &Ui, area: Rect) {
    let p = ui.painter();
    let (step, lean) = (26.0, EDGE);
    let stripe = |i: i32| [RED, STAMP, BLUE, STAMP][i.rem_euclid(4) as usize];
    let bars = [
        (Rect::from_min_size(area.min, vec2(area.width(), EDGE)), true),
        (Rect::from_min_max(area.left_bottom() - vec2(0.0, EDGE), area.max), true),
        (Rect::from_min_size(area.min, vec2(EDGE, area.height())), false),
        (Rect::from_min_max(area.right_top() - vec2(EDGE, 0.0), area.max), false),
    ];
    for (bar, flat) in bars {
        let p = p.with_clip_rect(bar);
        p.rect_filled(bar, 0.0, STAMP);
        let long = if flat { bar.width() } else { bar.height() };
        for i in -1..(long / step) as i32 + 2 {
            let at = i as f32 * step;
            let corners = if flat {
                [(at + lean, 0.0), (at + lean + step, 0.0), (at + step, EDGE), (at, EDGE)]
            } else {
                [(0.0, at + lean), (EDGE, at), (EDGE, at + step), (0.0, at + lean + step)]
            };
            let points = corners.map(|(x, y)| bar.min + vec2(x, y)).to_vec();
            p.add(Shape::convex_polygon(points, stripe(i), Stroke::NONE));
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let finished = self.download.as_ref().and_then(|d| d.lock().unwrap().1.take());
        if let Some(problem) = finished {
            (self.download, self.models) = (None, fetch::ready_to_listen());
            self.problem = Some(problem).filter(|p| !p.is_empty());
        }
        let trouble = self.board.problem.lock().unwrap().take();
        if let Some(trouble) = trouble {
            self.end();
            self.problem = Some(trouble);
        }
        if let Some(file) = ui.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf())) {
            self.read(&file);
        }
        self.listen();
        let busy = self
            .desk
            .as_ref()
            .is_some_and(|d| d.turns().iter().any(|t| matches!(t.state, State::Waiting | State::Writing)));
        let resting = matches!(self.call, Call::None);
        if resting && self.looked.elapsed() > Duration::from_secs(4) {
            (self.devices, self.looked) = (live::devices(), Instant::now());
        }
        ui.ctx().request_repaint_after(Duration::from_millis(if busy || !resting { 60 } else { 2000 }));

        edge(ui, ui.max_rect());
        let side = |top: i8, bottom: i8| {
            egui::Frame::new().fill(PAPER).inner_margin(egui::Margin {
                left: 20,
                right: 20,
                top,
                bottom,
            })
        };
        egui::CentralPanel::default().frame(egui::Frame::new().outer_margin(EDGE)).show(ui, |ui| {
            egui::Panel::top("head")
                .frame(side(12, 4))
                .show_separator_line(false)
                .show(ui, |ui| self.head(ui));
            egui::Panel::bottom("foot")
                .frame(side(4, 14))
                .show_separator_line(false)
                .show(ui, |ui| self.foot(ui));
            egui::CentralPanel::default().frame(side(0, 0)).show(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.sheet(ui));
            });
        });
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.end();
    }
}
