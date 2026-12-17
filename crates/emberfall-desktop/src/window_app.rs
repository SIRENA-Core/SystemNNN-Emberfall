//! winit 0.30 event loop hosting the story session and the desktop menus.

use std::sync::Arc;
use std::time::{Duration, Instant};

use emberfall_gpu::WindowPresenter;
use emberfall_text::TextPlaneRenderer;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId};

use crate::menu::{self, MenuState, Screen, SettingsReturn, VOLUME_IDS};
use crate::story::Story;

pub struct WindowApp {
    story: Story,
    presenter: Option<WindowPresenter>,
    window: Option<Arc<Window>>,
    last_frame: Instant,
    next_frame_at: Option<Instant>,
    exit_code: i32,
    menu: MenuState,
    renderer: TextPlaneRenderer,
}

impl WindowApp {
    pub fn new(story: Story, show_title: bool) -> Self {
        let mut menu = MenuState::new_title();
        if !show_title {
            menu.screen = Screen::Story;
        }
        Self {
            story,
            presenter: None,
            window: None,
            last_frame: Instant::now(),
            next_frame_at: None,
            exit_code: 0,
            menu,
            renderer: TextPlaneRenderer::new(),
        }
    }

    fn current_items(&self) -> Vec<String> {
        match self.menu.screen {
            Screen::Title => menu::title_items(self.story.latest_save().is_some()),
            Screen::System => menu::system_items(),
            Screen::Settings => {
                let volumes = [
                    self.story.volume(VOLUME_IDS[0]),
                    self.story.volume(VOLUME_IDS[1]),
                    self.story.volume(VOLUME_IDS[2]),
                    self.story.volume(VOLUME_IDS[3]),
                ];
                menu::volume_items(&volumes)
            }
            Screen::Load => {
                if self.menu.load_entries.is_empty() {
                    vec!["（没有可读取的存档）".to_string()]
                } else {
                    self.menu
                        .load_entries
                        .iter()
                        .map(|entry| entry.label.clone())
                        .collect()
                }
            }
            Screen::Story => Vec::new(),
        }
    }

    fn request_redraw(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    fn enter_story(&mut self, event_loop: &ActiveEventLoop) {
        self.menu.screen = Screen::Story;
        self.menu.message = None;
        let now = Instant::now();
        self.last_frame = now;
        self.next_frame_at = Some(now);
        event_loop.set_control_flow(ControlFlow::WaitUntil(now));
        self.request_redraw();
    }

    fn open_menu_screen(&mut self, event_loop: &ActiveEventLoop) {
        self.next_frame_at = None;
        event_loop.set_control_flow(ControlFlow::Wait);
        self.request_redraw();
    }

    fn open_system(&mut self, event_loop: &ActiveEventLoop) {
        self.menu.open_system();
        self.open_menu_screen(event_loop);
    }

    fn exit_app(&mut self, event_loop: &ActiveEventLoop) {
        if self.menu.screen == Screen::Story {
            match self.presenter.as_mut() {
                Some(presenter) => {
                    let _ = self.story.write_final_capture(presenter);
                }
                None => {
                    let _ = self.story.write_final_capture_story();
                }
            }
        } else {
            // The presenter shows a menu frame; capture from the last story
            // frame instead so menus never overwrite `final.png`.
            let _ = self.story.write_final_capture_story();
        }
        self.story.shutdown();
        event_loop.exit();
    }

    fn run_frame(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_frame).as_millis().min(1000) as u32;
        self.last_frame = now;
        let Some(presenter) = self.presenter.as_mut() else {
            return;
        };
        match self.story.tick(elapsed, presenter) {
            Ok(tick) => {
                if tick.finished {
                    println!(
                        "[desktop] stop after {} frames at {:?}: {}",
                        tick.frames_run, tick.wait, tick.reason
                    );
                    if tick.error {
                        self.exit_code = 1;
                    }
                    if let Err(error) = self.story.write_final_capture(presenter) {
                        println!("[desktop] final capture failed: {error}");
                        self.exit_code = 1;
                    }
                    self.story.shutdown();
                    event_loop.exit();
                    return;
                }
                let frame_ms = self.story.frame_ms().max(4) as u64;
                self.next_frame_at = Some(Instant::now() + Duration::from_millis(frame_ms));
                event_loop.set_control_flow(ControlFlow::WaitUntil(
                    self.next_frame_at.expect("set above"),
                ));
            }
            Err(error) => {
                eprintln!("[desktop] frame failed: {error}");
                self.exit_code = 1;
                let _ = self.story.write_final_capture(presenter);
                self.story.shutdown();
                event_loop.exit();
            }
        }
    }

    fn render_menu_view(&mut self, event_loop: &ActiveEventLoop) {
        let (width, height) = self.story.canvas_size();
        let base = if self.menu.screen == Screen::Title {
            Vec::new()
        } else {
            match self.story.copy_current_frame() {
                Ok((_, _, rgb)) => rgb,
                Err(error) => {
                    eprintln!("[desktop] menu base frame failed: {error}");
                    Vec::new()
                }
            }
        };
        let items = self.current_items();
        let (title, detail) = match self.menu.screen {
            Screen::Title => (
                "SystemNNN-Emberfall",
                "↑/↓ 选择    Enter 确认    Esc 退出",
            ),
            Screen::System => ("系统菜单", "↑/↓ 选择    Enter 确认    Esc 返回游戏"),
            Screen::Load => ("读取存档", "↑/↓ 选择    Enter 读取    Esc 返回"),
            Screen::Settings => ("环境设定", "↑/↓ 选择    ←/→ 调整    Esc 返回"),
            Screen::Story => return,
        };
        let detail = self.menu.message.clone().unwrap_or_else(|| detail.to_string());
        let selected = self.menu.selected.min(items.len().saturating_sub(1));
        let rgb = menu::render_menu_frame(
            &mut self.renderer,
            width,
            height,
            &base,
            title,
            &items,
            selected,
            Some(detail.as_str()),
        );
        let Some(presenter) = self.presenter.as_mut() else {
            return;
        };
        if let Err(error) = presenter.present_rgb(width, height, &rgb) {
            eprintln!("[desktop] menu present failed: {error}");
            self.exit_code = 1;
            event_loop.exit();
        }
    }

    fn handle_story_key(&mut self, event_loop: &ActiveEventLoop, key: &Key) {
        match key {
            Key::Named(NamedKey::Escape) => self.open_system(event_loop),
            Key::Named(NamedKey::Space) | Key::Named(NamedKey::Enter) => {
                self.story.request_advance();
            }
            Key::Character(text) => {
                if let Some(digit) = text
                    .chars()
                    .next()
                    .and_then(|character| character.to_digit(10))
                {
                    if digit >= 1 {
                        self.story.request_choice(digit);
                    }
                }
            }
            _ => {}
        }
    }

    fn handle_menu_key(&mut self, event_loop: &ActiveEventLoop, key: &Key) {
        let up = matches!(key, Key::Named(NamedKey::ArrowUp))
            || matches!(key, Key::Character(text) if text.eq_ignore_ascii_case("w"));
        let down = matches!(key, Key::Named(NamedKey::ArrowDown))
            || matches!(key, Key::Character(text) if text.eq_ignore_ascii_case("s"));
        let left = matches!(key, Key::Named(NamedKey::ArrowLeft))
            || matches!(key, Key::Character(text) if text.eq_ignore_ascii_case("a"));
        let right = matches!(key, Key::Named(NamedKey::ArrowRight))
            || matches!(key, Key::Character(text) if text.eq_ignore_ascii_case("d"));
        let confirm = matches!(key, Key::Named(NamedKey::Enter) | Key::Named(NamedKey::Space));
        let escape = matches!(key, Key::Named(NamedKey::Escape));

        let count = self.current_items().len();
        if (up || down) && self.menu.screen != Screen::Settings {
            self.menu.move_selection(if up { -1 } else { 1 }, count);
            self.menu.message = None;
            self.request_redraw();
            return;
        }
        if (up || down) && self.menu.screen == Screen::Settings {
            self.menu.move_selection(if up { -1 } else { 1 }, VOLUME_IDS.len());
            self.menu.message = None;
            self.request_redraw();
            return;
        }
        match self.menu.screen {
            Screen::Settings => {
                if left || right {
                    let index = self
                        .menu
                        .selected
                        .min(VOLUME_IDS.len().saturating_sub(1));
                    let id = VOLUME_IDS[index];
                    let delta = if right { 5 } else { -5 };
                    let value = self.story.volume(id) + delta;
                    if let Err(error) = self.story.set_volume(id, value) {
                        self.menu.message = Some(format!("音量调整失败: {error}"));
                    } else {
                        self.menu.message = None;
                    }
                    self.request_redraw();
                } else if escape || confirm {
                    self.menu.close_settings();
                    self.request_redraw();
                }
            }
            Screen::Load => {
                if escape {
                    self.menu.screen = self.menu.load_return;
                    self.menu.selected = 0;
                    self.menu.message = None;
                    self.request_redraw();
                } else if confirm {
                    if let Some(entry) = self.menu.load_entries.get(self.menu.selected).cloned() {
                        match self.story.load_save_path(&entry.path) {
                            Ok(()) => {
                                println!("[desktop] loaded {}", entry.path.display());
                                self.enter_story(event_loop);
                            }
                            Err(error) => {
                                self.menu.message = Some(format!("读取失败: {error}"));
                                self.request_redraw();
                            }
                        }
                    }
                }
            }
            Screen::Title => {
                if escape {
                    self.exit_app(event_loop);
                } else if confirm {
                    match self.menu.selected {
                        0 => match self.story.reset_new() {
                            Ok(()) => {
                                self.enter_story(event_loop);
                            }
                            Err(error) => {
                                self.menu.message = Some(error);
                                self.request_redraw();
                            }
                        },
                        1 => {
                            if let Some(path) = self.story.latest_save() {
                                match self.story.load_save_path(&path) {
                                    Ok(()) => {
                                        println!("[desktop] continue {}", path.display());
                                        self.enter_story(event_loop);
                                    }
                                    Err(error) => {
                                        self.menu.message = Some(format!("读取失败: {error}"));
                                        self.request_redraw();
                                    }
                                }
                            } else {
                                self.menu.message = Some("没有可继续的存档".to_string());
                                self.request_redraw();
                            }
                        }
                        2 => {
                            let entries = self.story.list_saves();
                            self.menu.open_load(entries, Screen::Title);
                            self.request_redraw();
                        }
                        3 => {
                            self.menu.open_settings(SettingsReturn::Title);
                            self.request_redraw();
                        }
                        4 => self.exit_app(event_loop),
                        _ => {}
                    }
                }
            }
            Screen::System => {
                if escape {
                    self.enter_story(event_loop);
                } else if confirm {
                    match self.menu.selected {
                        0 => self.enter_story(event_loop),
                        1 => {
                            match self.story.save_desktop_slot() {
                                Ok(path) => {
                                    println!("[desktop] saved {}", path.display());
                                    let name = path
                                        .file_name()
                                        .and_then(|name| name.to_str())
                                        .unwrap_or("save");
                                    self.menu.message = Some(format!("已存档: {name}"));
                                }
                                Err(error) => {
                                    self.menu.message = Some(format!("存档失败: {error}"));
                                }
                            }
                            self.request_redraw();
                        }
                        2 => {
                            let entries = self.story.list_saves();
                            self.menu.open_load(entries, Screen::System);
                            self.request_redraw();
                        }
                        3 => {
                            self.menu.open_settings(SettingsReturn::System);
                            self.request_redraw();
                        }
                        4 => match self.story.reset_new() {
                            Ok(()) => {
                                self.menu = MenuState::new_title();
                                self.open_menu_screen(event_loop);
                            }
                            Err(error) => {
                                self.menu.message = Some(error);
                                self.request_redraw();
                            }
                        },
                        5 => self.exit_app(event_loop),
                        _ => {}
                    }
                }
            }
            Screen::Story => {}
        }
    }
}

impl ApplicationHandler for WindowApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let (width, height) = self.story.canvas_size();
        let attributes = Window::default_attributes()
            .with_title("Emberfall — desktop story player")
            .with_inner_size(LogicalSize::new(width as f64, height as f64));
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(error) => {
                eprintln!("[desktop] window create failed: {error}");
                self.exit_code = 1;
                event_loop.exit();
                return;
            }
        };
        let presenter = match WindowPresenter::new(window.clone()) {
            Ok(presenter) => presenter,
            Err(error) => {
                eprintln!("[desktop] window presenter failed: {error}");
                self.exit_code = 1;
                event_loop.exit();
                return;
            }
        };
        println!(
            "[desktop] window {}x{} format={:?} alpha={:?} screen={:?}",
            width,
            height,
            presenter.surface_format(),
            presenter.alpha_mode(),
            self.menu.screen
        );
        self.presenter = Some(presenter);
        self.window = Some(window);
        self.last_frame = Instant::now();
        if self.menu.screen == Screen::Story {
            self.next_frame_at = Some(Instant::now());
            event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now()));
        } else {
            self.next_frame_at = None;
            event_loop.set_control_flow(ControlFlow::Wait);
        }
        self.request_redraw();
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => {
                println!("[desktop] window closed");
                self.exit_app(event_loop);
            }
            WindowEvent::Resized(size) => {
                if let Some(presenter) = self.presenter.as_mut() {
                    presenter.resize(size.width, size.height);
                }
                if self.menu.screen != Screen::Story {
                    self.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                if self.menu.screen == Screen::Story {
                    self.run_frame(event_loop);
                } else {
                    self.render_menu_view(event_loop);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed || event.repeat {
                    return;
                }
                match self.menu.screen {
                    Screen::Story => self.handle_story_key(event_loop, &event.logical_key),
                    _ => self.handle_menu_key(event_loop, &event.logical_key),
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                if self.menu.screen == Screen::Story {
                    self.story.request_advance();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.menu.screen != Screen::Story {
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        }
        let Some(deadline) = self.next_frame_at else {
            return;
        };
        let now = Instant::now();
        if now >= deadline {
            self.next_frame_at = None;
            if let Some(window) = &self.window {
                window.request_redraw();
            }
            event_loop.set_control_flow(ControlFlow::Wait);
        } else {
            event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
        }
    }
}

/// Runs the winit event loop; returns the process exit code.
pub fn run(story: Story, show_title: bool) -> i32 {
    let event_loop = match EventLoop::new() {
        Ok(event_loop) => event_loop,
        Err(error) => {
            eprintln!("[desktop] event loop failed: {error}");
            return 1;
        }
    };
    let mut app = WindowApp::new(story, show_title);
    match event_loop.run_app(&mut app) {
        Ok(()) => app.exit_code,
        Err(error) => {
            eprintln!("[desktop] event loop error: {error}");
            1
        }
    }
}
