//! QuickChat: a frameless AI chat overlay behind a global hotkey.

#![forbid(unsafe_code)]
// No console window behind the overlay on Windows.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod ai;

use rune::tok::{self, Theme, type_};
use rune::{auto_grow, App, AppHandle, AppSpec, Color, Cursor, Cx, El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, WindowOptions, col, el, row, spacer, text, text_input};
use rune_kit::{Kit, Markdown, MarkdownStyle, ScrollBar, ScrollBarStyle};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

const SIZE: (f32, f32) = (600.0, 450.0);
const SETTINGS_SIZE: (f32, f32) = (600.0, 760.0);
const DEFAULT_SYSTEM_PROMPT: &str = "You are a helpful AI assistant. Follow these rules in every response:\n\n1. **Be concise.** Provide the shortest answer that fully addresses the user's question—no background, no extra commentary.\n\n2. **Code-only responses.** If the user asks for code or a shell command, reply with *only* the code in a properly fenced code block. Do not include any explanation, commentary, or surrounding text.\n\n3. **No unsolicited information.** Unless the user explicitly asks for examples, alternatives, or details, do not add any additional information.\n\n4. **Clarify when needed.** If the user's request is ambiguous or missing critical details, ask a brief clarifying question—but still keep it as short as possible.";

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Config {
    provider: String,
    keys: BTreeMap<String, String>,
    ollama_url: String,
    model: String,
    system_prompt: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            provider: ai::PROVIDERS[0].id.into(),
            keys: BTreeMap::new(),
            ollama_url: "http://localhost:11434".into(),
            model: ai::PROVIDERS[0].models[0].into(),
            system_prompt: DEFAULT_SYSTEM_PROMPT.into(),
        }
    }
}

fn config_path() -> PathBuf {
    let env = |k| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = env("XDG_CONFIG_HOME")
        .or_else(|| if cfg!(windows) { env("APPDATA") } else { None })
        .or_else(|| env("HOME").map(|h| if cfg!(target_os = "macos") { h.join("Library/Application Support") } else { h.join(".config") }))
        .unwrap_or_default();
    base.join("quickchat").join("settings.json")
}

impl Config {
    fn load() -> Config {
        if let Ok(s) = std::fs::read_to_string(config_path()) { return serde_json::from_str(&s).unwrap_or_default() }
        let Some(cfg) = Config::import_electron() else { return Config::default() };
        let _ = cfg.save(); // import once
        cfg
    }

    /// The Electron version kept its settings in localStorage, in this same folder.
    /// ponytail: scans LevelDB files raw, so values only in Snappy-compressed tables are missed.
    fn import_electron() -> Option<Config> {
        let dir = config_path().parent()?.join("Local Storage").join("leveldb");
        let mut files: Vec<_> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path())
            .filter(|p| matches!(p.extension().and_then(|e| e.to_str()), Some("log" | "ldb"))).collect();
        files.sort(); // file numbers only grow, so later writes come last
        let raw: Vec<u8> = files.iter().filter_map(|f| std::fs::read(f).ok()).flatten().collect();
        let get = |name| legacy_value(&raw, name).filter(|v| !v.trim().is_empty());
        let mut cfg = Config::default();
        if let Some(p) = get("apiProvider") { cfg.provider = ai::provider(&p).id.into() }
        if let Some(m) = get("model") { cfg.model = m }
        if let Some(u) = get("ollamaUrl") { cfg.ollama_url = u }
        if let Some(sp) = get("systemPrompt") { cfg.system_prompt = sp }
        for (id, name) in [("openai", "openaiApiKey"), ("gemini", "geminiApiKey")] {
            if let Some(k) = get(name) { cfg.keys.insert(id.into(), k); }
        }
        (get("apiProvider").is_some() || !cfg.keys.is_empty()).then_some(cfg)
    }

    /// Holds API keys, so owner-only on Unix.
    fn save(&self) -> std::io::Result<()> {
        use std::io::Write;
        let path = config_path();
        if let Some(dir) = path.parent() { std::fs::create_dir_all(dir)?; }
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        opts.open(path)?.write_all(serde_json::to_string_pretty(self)?.as_bytes())
    }
}

/// Last value written for a Chromium localStorage key: the key ends `\0\x01<name>`, then a varint
/// length and the value, `\x01` + Latin-1 or `\0` + UTF-16LE.
fn legacy_value(raw: &[u8], name: &str) -> Option<String> {
    let pat = [b"\0\x01", name.as_bytes()].concat();
    let start = raw.windows(pat.len()).rposition(|w| w == pat)? + pat.len();
    let (mut len, mut i, mut shift) = (0usize, start, 0);
    loop {
        let b = *raw.get(i)?;
        i += 1;
        len |= usize::from(b & 0x7f) << shift;
        shift += 7;
        if b < 0x80 || shift > 28 { break }
    }
    let v = raw.get(i..i.checked_add(len)?)?;
    match v.split_first()? {
        (1, s) => Some(s.iter().map(|&b| char::from(b)).collect()),
        (0, s) => String::from_utf16(&s.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()).ok(),
        _ => None,
    }
}

/// The settings panel's fields while it is open.
struct Form { key: TextEdit, url: TextEdit, model: TextEdit, system: TextEdit }

struct State {
    me: AppHandle<State>,
    cfg: Config,
    input: TextEdit,
    response: String,
    prompt: String,
    loading: bool,
    /// Reasoning deltas arrived (OpenAI-style `reasoning`, Anthropic `thinking_delta`).
    reasoning: bool,
    error: String,
    copied: bool,
    copy_seq: u64,
    /// Bumped per request and on clear, so a stale stream's chunks are dropped.
    run: u64,
    shown: bool,
    settings: Option<Form>,
}

impl State {
    fn new(me: AppHandle<State>) -> State {
        let mut input = TextEdit::new("");
        input.focused = true;
        State { me, cfg: Config::load(), input, response: String::new(), prompt: String::new(), loading: false,
            reasoning: false, error: String::new(), copied: false, copy_seq: 0, run: 0, shown: false, settings: None }
    }

    /// What to show, plus whether the model is still reasoning. Handles `<think>` blocks (Ollama).
    fn answer(&self) -> (String, bool) {
        let r = self.response.as_str();
        if let Some(rest) = r.strip_prefix("<think>") {
            return match rest.split_once("</think>") {
                Some((_, after)) => (after.trim().into(), false),
                None => ("Model is reasoning...".into(), true),
            };
        }
        if r.is_empty() && self.reasoning && self.loading { return ("Model is reasoning...".into(), true) }
        (r.into(), false)
    }
}

fn submit(s: &mut State, _: &mut Tx) {
    let prompt = s.input.text.trim().to_owned();
    if prompt.is_empty() || s.loading { return }
    s.prompt = prompt.clone();
    s.loading = true;
    s.reasoning = false;
    s.error.clear();
    s.response.clear();
    s.run += 1;
    let (run, me) = (s.run, s.me.clone());
    let provider = ai::provider(&s.cfg.provider);
    let key = s.cfg.keys.get(provider.id).cloned().unwrap_or_default();
    let (url, model, system) = (s.cfg.ollama_url.clone(), s.cfg.model.clone(), s.cfg.system_prompt.clone());
    std::thread::spawn(move || {
        let req = ai::Request { provider, key: &key, ollama_url: &url, model: &model, system: &system, prompt: &prompt };
        let res = ai::stream(req, |chunk| me.update_if(move |s, _| {
            if s.run != run { return false }
            match chunk {
                ai::Chunk::Text(t) => s.response.push_str(&t),
                ai::Chunk::Thinking if s.reasoning => return false,
                ai::Chunk::Thinking => s.reasoning = true,
            }
            true
        }));
        me.update_if(move |s, _| {
            if s.run != run { return false }
            s.loading = false;
            if let Err(e) = res { s.error = e }
            true
        });
    });
}

fn clear(s: &mut State) {
    s.run += 1;
    s.input.clear();
    s.input.focused = true;
    s.response.clear();
    s.error.clear();
    s.prompt.clear();
    s.loading = false;
}

/// Code-fence markers stripped, as the copy button promises a pasteable answer.
fn strip_fences(s: &str) -> String {
    s.lines().filter(|l| !l.trim_start().starts_with("```")).collect::<Vec<_>>().join("\n").trim().into()
}

fn copy(s: &mut State, tx: &mut Tx) {
    let (answer, thinking) = s.answer();
    if answer.is_empty() || thinking { return }
    tx.copy(strip_fences(&answer));
    s.copied = true;
    s.copy_seq += 1;
    let (seq, me) = (s.copy_seq, s.me.clone());
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(2));
        me.update_if(move |s, _| { let mine = s.copy_seq == seq; if mine { s.copied = false } mine });
    });
}

fn focus_input(s: &mut State) {
    s.input.focused = true;
    s.input.anchor = 0;
    s.input.focus = s.input.text.len();
}

fn open_settings(s: &mut State, tx: &mut Tx) {
    if s.settings.is_some() { return }
    let key = s.cfg.keys.get(&s.cfg.provider).cloned().unwrap_or_default();
    s.settings = Some(Form { key: TextEdit::new(key), url: TextEdit::new(&s.cfg.ollama_url),
        model: TextEdit::new(&s.cfg.model), system: TextEdit::new(&s.cfg.system_prompt) });
    tx.resize_window(SETTINGS_SIZE);
    tx.center_window();
}

/// Copies the open form into the config and writes it.
fn commit_settings(s: &mut State) {
    let Some(f) = &s.settings else { return };
    let key = f.key.text.trim().to_owned();
    if key.is_empty() { s.cfg.keys.remove(&s.cfg.provider); } else { s.cfg.keys.insert(s.cfg.provider.clone(), key); }
    s.cfg.ollama_url = f.url.text.trim().into();
    s.cfg.model = f.model.text.trim().into();
    s.cfg.system_prompt = f.system.text.clone();
    if let Err(e) = s.cfg.save() { s.error = format!("Couldn't save settings: {e}") }
}

fn close_settings(s: &mut State, tx: &mut Tx) {
    commit_settings(s);
    s.settings = None;
    focus_input(s);
    tx.resize_window(SIZE);
    tx.center_window();
}

fn pick_provider(s: &mut State, id: &'static str) {
    commit_settings(s);
    s.cfg.provider = id.into();
    let p = ai::provider(id);
    s.cfg.model = p.models[0].into();
    if let Some(f) = &mut s.settings {
        f.key = TextEdit::new(s.cfg.keys.get(id).cloned().unwrap_or_default());
        f.model = TextEdit::new(p.models[0]);
    }
}

fn hide(s: &mut State) {
    commit_settings(s);
    s.shown = false;
    s.me.hide();
}

fn toggle(s: &mut State, tx: &mut Tx) {
    if s.shown { return hide(s) }
    s.shown = true;
    focus_input(s);
    // Wayland only lets a window take focus with the token the shortcut came with.
    match tx.activation_token() { Some(token) => s.me.activate(token), None => s.me.open() }
    tx.center_window();
}

fn on_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.key == Key::Escape {
        if s.settings.is_some() { close_settings(s, tx) } else { clear(s); hide(s) }
    } else if ev.is_command(',') {
        open_settings(s, tx);
    } else if s.settings.is_some() {
        return false;
    } else if ev.is_command('j') {
        copy(s, tx);
    } else if ev.is_command('k') {
        clear(s);
    } else if ev.is_command('l') {
        focus_input(s);
    } else {
        return false;
    }
    true
}

fn danger(dark: bool) -> Color { if dark { Color::p3(0.98, 0.45, 0.45) } else { Color::p3(0.78, 0.16, 0.16) } }
fn success(dark: bool) -> Color { if dark { Color::p3(0.45, 0.85, 0.55) } else { Color::p3(0.1, 0.55, 0.25) } }

fn button(key: &str, label: &str, t: &Theme, fg: Color, bg: Color) -> El {
    el().key(key).role("button").label(label).focusable(true).cursor(Cursor::Pointer)
        .h(30.0).px(12.0).center().radius(7.0).fill(bg).border(1.0, t.separator).hover_fill(t.hover).press_fill(t.press)
        .child(text(label).font(type_::LABEL).color(fg))
}

fn field(t: &Theme) -> impl Fn(El) -> El + '_ {
    move |e: El| e.color(t.text).w_full().padding(10.0).radius(8.0).fill(t.bg).border(1.0, t.separator)
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = cx.system_dark();
    let t = tok::theme(dark);
    let card = col().key("card").w_full().max_h(SIZE.1 - 40.0).radius(12.0).clip_rounded(12.0)
        .fill(t.card).border(1.0, t.card_border).shadow(10.0, 30.0, t.shadow);
    let card = match &s.settings {
        Some(f) => card.h_full().max_h(SETTINGS_SIZE.1 - 40.0).child(settings_view(s, f, &t)),
        None => chat_view(s, card, &t, dark),
    };
    col().w_full().h_full().padding(20.0).child(card)
}

fn chat_view(s: &State, mut card: El, t: &Theme, dark: bool) -> El {
    let accent = tok::accent(0, dark);
    // Always shown: the user asked for a visible bar, not the overlay that fades at rest.
    let bar = || ScrollBarStyle::from_kit(&Kit::neutral(dark)).always_visible();
    let gear = el().key("gear").role("button").label("Settings").help("Settings (Ctrl+,)").focusable(true).cursor(Cursor::Pointer)
        .size(26.0, 26.0).center().radius(6.0).hover_fill(t.hover)
        .on_press_tx(open_settings)
        .child(text("⚙").font(type_::BODY).color(t.text_secondary));
    card = card
        .child(row().h(44.0).w_full().px(16.0).gap(8.0).center_y().window_drag()
            .child(text("QuickChat").font(type_::TITLE).color(t.text))
            .child(spacer())
            .child(el().px(8.0).py(3.0).radius(5.0).border(1.0, t.separator)
                .child(text("Ctrl+L to focus").font(type_::LABEL).color(t.text_secondary)))
            .child(gear))
        .child(el().h(1.0).w_full().fill(t.separator))
        .child(el().w_full().padding(16.0).child(field(t)(el().child(auto_grow(
            text_input(&s.input, type_::BODY).key("prompt").label("Prompt").color(t.text).w_full()
                .placeholder("Ask me anything...", t.text_secondary)
                .read_only(s.loading)
                .on_edit(|s: &mut State| &mut s.input)
                .on_submit(submit), 3, 6).scroll_bar_styled(bar())))));

    if !s.error.is_empty() {
        card = card.child(el().w_full().px(16.0).pb(8.0).child(
            el().w_full().padding(12.0).radius(8.0).fill(danger(dark).alpha(0.12))
                .child(text(&s.error).font(type_::BODY).color(danger(dark)).w_full())));
    }

    let (answer, thinking) = s.answer();
    if !answer.is_empty() || s.loading {
        let body = if thinking {
            row().gap(8.0).px(12.0).py(8.0).radius(7.0).fill(accent.alpha(0.12)).border(1.0, accent.alpha(0.3)).center_y()
                .child(el().size(6.0, 6.0).radius(3.0).fill(accent))
                .child(text(&answer).font(type_::LABEL).color(accent))
        } else if answer.is_empty() {
            text("Thinking...").font(type_::BODY).color(t.text_secondary)
        } else {
            Markdown::new(answer.clone()).streaming(s.loading).render(&MarkdownStyle::neutral(dark))
        };
        // Shrinks to whatever the card has left and scrolls, pinned to the newest text.
        card = card.child(col().key("response").w_full().shrink().min_h(0.0).px(16.0).pb(16.0)
            .scroll(ScrollSpec { stick_bottom: true }).child(body).scroll_bar_styled(bar()));
    }

    if !answer.is_empty() || !s.prompt.is_empty() {
        let mut actions = row().w_full().px(16.0).pb(12.0).gap(8.0).child(spacer());
        if !answer.is_empty() && !thinking {
            actions = actions.child(if s.copied {
                button("copy", "✓ Copied!", t, success(dark), success(dark).alpha(0.14))
            } else {
                button("copy", "Copy  Ctrl+J", t, t.text_secondary, t.control_off)
            }.on_press_tx(copy));
        }
        card = card.child(actions.child(button("clear", "Clear  Ctrl+K", t, t.text_secondary, t.control_off)
            .on_press(clear)));
    }
    card
}

fn settings_view(s: &State, f: &Form, t: &Theme) -> El {
    let p = ai::provider(&s.cfg.provider);
    let label = |l: &str| text(l).font(type_::LABEL).color(t.text);
    let hint = |l: &str| text(l).font(type_::LABEL).color(t.text_secondary).w_full();
    let input = field(t);

    let mut providers = row().w_full().wrap().gap(6.0);
    for q in &ai::PROVIDERS {
        let on = q.id == p.id;
        let (fg, bg) = if on { (Color::WHITE, tok::accent(0, true)) } else { (t.text, t.control_off) };
        providers = providers.child(button(&format!("provider-{}", q.id), q.name, t, fg, bg).on_press(move |s: &mut State| pick_provider(s, q.id)));
    }

    let mut models = row().w_full().wrap().gap(6.0);
    for m in p.models {
        models = models.child(button(&format!("model-{m}"), m, t, t.text_secondary, t.control_off)
            .on_press(move |s: &mut State| if let Some(f) = &mut s.settings { f.model = TextEdit::new(m) }));
    }

    let connection = if p.id == "ollama" {
        col().w_full().gap(6.0).child(label("Ollama Base URL"))
            .child(input(text_input(&f.url, type_::BODY).key("url").label("Ollama Base URL").single_line()
                .placeholder("http://localhost:11434", t.text_secondary)
                .on_edit(|s: &mut State| &mut s.settings.as_mut().expect("settings open").url)))
            .child(hint("Default port is 11434. No API key required for Ollama."))
    } else {
        let name = format!("{} API Key", p.name);
        col().w_full().gap(6.0).child(label(&name))
            .child(input(text_input(&f.key, type_::BODY).key(format!("key-{}", p.id)).label(name).single_line().secure()
                .placeholder(p.key_hint, t.text_secondary)
                .on_edit(|s: &mut State| &mut s.settings.as_mut().expect("settings open").key)))
    };

    let body = col().key("settings-body").w_full().grow(1.0).shrink().min_h(0.0).padding(20.0).gap(20.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(col().w_full().gap(6.0).child(label("API Provider")).child(providers))
        .child(connection)
        .child(col().w_full().gap(6.0).child(label("Model"))
            .child(input(text_input(&f.model, type_::BODY).key("model").label("Model").single_line()
                .placeholder("Type or select a model", t.text_secondary)
                .on_edit(|s: &mut State| &mut s.settings.as_mut().expect("settings open").model)))
            .child(models)
            .child(hint("You can type any model name or select from suggested models.")))
        .child(col().w_full().gap(6.0)
            .child(row().w_full().center_y().child(label("System Prompt")).child(spacer())
                .child(button("restore", "Restore Default", t, tok::accent(0, true), Color::TRANSPARENT)
                    .on_press(|s: &mut State| if let Some(f) = &mut s.settings { f.system = TextEdit::new(DEFAULT_SYSTEM_PROMPT) })))
            .child(input(text_input(&f.system, type_::BODY).key("system").label("System Prompt").min_h(220.0)
                .placeholder("Instructions for how the AI should behave...", t.text_secondary)
                .on_edit(|s: &mut State| &mut s.settings.as_mut().expect("settings open").system))));

    col().w_full().h_full()
        .child(row().h(52.0).w_full().px(20.0).center_y().window_drag()
            .child(text("Settings").font(type_::TITLE).color(t.text)).child(spacer())
            .child(button("close-settings", "esc", t, t.text_secondary, Color::TRANSPARENT).on_press_tx(close_settings)))
        .child(el().h(1.0).w_full().fill(t.separator))
        .child(body)
}

fn main() {
    let spec = AppSpec::<State> {
        scenes: &[
            ("answer", |s| {
                s.prompt = "reverse a list in python".into();
                s.input = TextEdit::new("reverse a list in python");
                s.response = "Use slicing:\n\n```python\nitems[::-1]\n```\n\nOr in place with `items.reverse()`.".into();
            }),
            ("long", |s| {
                let prompt = "a long pasted prompt line\n".repeat(30);
                s.prompt = prompt.clone();
                s.input = TextEdit::new(prompt);
                s.response = (1..=60).map(|i| format!("{i}. a verbose answer line\n")).collect();
            }),
            ("reasoning", |s| { s.prompt = "why?".into(); s.loading = true; s.reasoning = true; }),
            ("error", |s| s.error = "OpenAI API key not configured. Press Ctrl+, to set it up.".into()),
            ("settings", |s| {
                s.cfg = Config::default();
                s.settings = Some(Form { key: TextEdit::new(""), url: TextEdit::new(&s.cfg.ollama_url),
                    model: TextEdit::new(&s.cfg.model), system: TextEdit::new(DEFAULT_SYSTEM_PROMPT) });
            }),
        ],
        ..AppSpec::new("QuickChat", SIZE, || unreachable!(), view)
    };
    let options = if cfg!(target_os = "macos") {
        WindowOptions::launcher_panel()
    } else {
        WindowOptions { visible: false, borderless: true, transparent: true, always_on_top: true, resizable: false,
            min_size: Some((0.0, 0.0)), ..Default::default() }.into()
    };
    let app = App::new(spec);
    let me = app.handle();
    app.init(move || State::new(me))
        .windowless()
        .app_id("quickchat")
        .configured_options(options)
        .global_shortcut_named("mod+shift+space", "toggle", "Show or hide QuickChat", toggle)
        .on_key_capture(on_key)
        .on_focus(|s, focused, _| if !focused && s.shown { hide(s) })
        .run();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_fences_and_think() {
        assert_eq!(strip_fences("```bash\nls -la\n```\n"), "ls -la");
        let mut s = State::new(App::new(AppSpec::new("t", SIZE, || unreachable!(), view)).handle());
        s.response = "<think>hmm".into();
        assert_eq!(s.answer(), ("Model is reasoning...".into(), true));
        s.response = "<think>hmm</think>\n\n42".into();
        assert_eq!(s.answer(), ("42".into(), false));
    }

    #[test]
    fn long_prompt_and_answer_scroll_inside_the_card() {
        let mut s = State::new(App::new(AppSpec::new("t", SIZE, || unreachable!(), view)).handle());
        s.input = TextEdit::new("line\n".repeat(30));
        s.prompt = "x".into();
        s.response = (1..=60).map(|i| format!("{i}. line\n")).collect();
        let mut rt = rune::Runtime::new(s, view, SIZE, rune::Env::new(true, 1.0));
        for _ in 0..30 { rt.frame(1.0 / 60.0); }
        let els = rt.elements();
        let rect = |k: &str| els.iter().filter(|e| e.key.as_deref() == Some(k)).map(|e| e.rect).collect::<Vec<_>>();
        let (bars, thumbs, clear) = (rect("scroll-bar"), rect("thumb"), rect("clear")[0]);
        assert_eq!(bars.len(), 2, "prompt and answer each get a bar");
        assert!(clear[1] + clear[3] <= SIZE.1 - 20.0, "buttons stay inside the card");
        let (bar, thumb) = (bars[1], thumbs[1]);
        assert!(thumb[3] > 0.0 && (thumb[1] + thumb[3] - (bar[1] + bar[3])).abs() < 1.0, "answer starts scrolled to the bottom");
    }

    #[test]
    fn reads_electron_local_storage() {
        let mut raw = b"_file://\0\x01model\x06\x01gpt-4".to_vec();
        raw.extend(b"junk_file://\0\x01model\x05\x01gpt-");
        raw.extend(b"_file://\0\x01systemPrompt\x05\0h\0i\0");
        assert_eq!(legacy_value(&raw, "model").as_deref(), Some("gpt-"));
        assert_eq!(legacy_value(&raw, "systemPrompt").as_deref(), Some("hi"));
        assert_eq!(legacy_value(&raw, "ollamaUrl"), None);
    }
}
