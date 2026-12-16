//! winit 0.30 event loop hosting the story session.

use std::sync::Arc;
use std::time::{Duration, Instant};

use emberfall_gpu::WindowPresenter;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId};

use crate::story::Story;

pub struct WindowApp {
    story: Story,
    presenter: Option<WindowPresenter>,
    window: Option<Arc<Window>>,
    last_frame: Instant,
    next_frame_at: Option<Instant>,
    exit_code: i32,
}

impl WindowApp {
    pub fn new(story: Story) -> Self {
        Self {
            story,
            presenter: None,
            window: None,
            last_frame: Instant::now(),
            next_frame_at: None,
            exit_code: 0,
        }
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
}

impl ApplicationHandler for WindowApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let (width, height) = self.story.canvas_size();
        let attributes = Window::default_attributes()
            .with_title("Emberfall — Phase 6 story player")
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
            "[desktop] window {}x{} format={:?} alpha={:?}",
            width,
            height,
            presenter.surface_format(),
            presenter.alpha_mode()
        );
        self.presenter = Some(presenter);
        self.window = Some(window);
        self.last_frame = Instant::now();
        self.next_frame_at = Some(Instant::now());
        event_loop.set_control_flow(ControlFlow::Wait);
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
                if let Some(presenter) = self.presenter.as_mut() {
                    let _ = self.story.write_final_capture(presenter);
                }
                self.story.shutdown();
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                if let Some(presenter) = self.presenter.as_mut() {
                    presenter.resize(size.width, size.height);
                }
            }
            WindowEvent::RedrawRequested => self.run_frame(event_loop),
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed || event.repeat {
                    return;
                }
                match &event.logical_key {
                    Key::Named(NamedKey::Escape) => {
                        println!("[desktop] escape pressed");
                        if let Some(presenter) = self.presenter.as_mut() {
                            let _ = self.story.write_final_capture(presenter);
                        }
                        self.story.shutdown();
                        event_loop.exit();
                    }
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
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                self.story.request_advance();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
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
pub fn run(story: Story) -> i32 {
    let event_loop = match EventLoop::new() {
        Ok(event_loop) => event_loop,
        Err(error) => {
            eprintln!("[desktop] event loop failed: {error}");
            return 1;
        }
    };
    let mut app = WindowApp::new(story);
    match event_loop.run_app(&mut app) {
        Ok(()) => app.exit_code,
        Err(error) => {
            eprintln!("[desktop] event loop error: {error}");
            1
        }
    }
}
