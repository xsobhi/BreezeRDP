use crate::{client::Session, input::scan};
use anyhow::Result;
use ironrdp_input::{MouseButton, MousePosition, Operation, Scancode, WheelRotations};
use minifb::{KeyRepeat, MouseButton as Button, MouseMode, ScaleMode, Window, WindowOptions};
use std::time::Duration;

fn actions(window: &Window, w: usize, h: usize) -> Vec<Operation> {
    let mut list = Vec::new();
    if let Some((x, y)) = window.get_unscaled_mouse_pos(MouseMode::Clamp) {
        let (ww, wh) = window.get_size();
        let x = (x * w as f32 / ww.max(1) as f32).clamp(0., (w - 1) as f32) as u16;
        let y = (y * h as f32 / wh.max(1) as f32).clamp(0., (h - 1) as f32) as u16;
        list.push(Operation::MouseMove(MousePosition { x, y }));
    }
    for key in window
        .get_keys_pressed(KeyRepeat::No)
        .into_iter()
        .filter_map(scan)
    {
        list.push(Operation::KeyPressed(Scancode::from_u16(key)));
    }
    for (local, remote) in [
        (Button::Left, MouseButton::Left),
        (Button::Right, MouseButton::Right),
        (Button::Middle, MouseButton::Middle),
    ] {
        list.push(if window.get_mouse_down(local) {
            Operation::MouseButtonPressed(remote)
        } else {
            Operation::MouseButtonReleased(remote)
        });
    }
    if let Some((dx, dy)) = window.get_scroll_wheel() {
        for (is_vertical, delta) in [(true, dy), (false, dx)] {
            if delta != 0.0 {
                list.push(Operation::WheelRotations(WheelRotations {
                    is_vertical,
                    rotation_units: (delta * 120.).round().clamp(-255., 255.) as i16,
                }));
            }
        }
    }
    for key in window.get_keys_released().into_iter().filter_map(scan) {
        list.push(Operation::KeyReleased(Scancode::from_u16(key)));
    }
    list
}

pub async fn show(mut session: Session) -> Result<()> {
    let (mut w, mut h) = (
        session.image.width() as usize,
        session.image.height() as usize,
    );
    let mut window = Window::new(
        "BreezeRDP",
        w,
        h,
        WindowOptions {
            resize: true,
            scale_mode: ScaleMode::Stretch,
            ..Default::default()
        },
    )?;
    window.set_target_fps(0);
    let mut pixels = vec![0u32; w * h];
    let mut tick = tokio::time::interval(Duration::from_millis(12));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut dirty = true;
    let mut focused = false;
    while window.is_open() {
        tokio::select! {
            outputs=session.read()=>{
                dirty|=session.outputs(outputs?).await?;
            }
            _=tick.tick()=>{
                if dirty{
                    (w,h)=(session.image.width() as usize,session.image.height() as usize);
                    pixels.resize(w*h,0);
                    for (dst,pixel) in pixels.iter_mut().zip(session.image.data().as_chunks::<4>().0){
                        *dst=u32::from_be_bytes([0,pixel[0],pixel[1],pixel[2]]);
                    }
                    dirty=false;
                }
                window.update_with_buffer(&pixels,w,h)?;
                if window.is_active() {
                    session.send(Some(actions(&window,w,h))).await?;
                    focused=true;
                } else if focused {
                    session.send(None).await?;
                    focused=false;
                }
            }
        }
    }
    session.close().await
}
