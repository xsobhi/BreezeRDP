//! A small window of ours on somebody's desktop, for what takes a while.
use crate::page::paint;
use anyhow::{Result, ensure};
use egui_software_backend::EguiSoftwareRender;
use x11rb::{
    connection::{Connection, RequestConnection as _},
    protocol::xproto::{self, ConnectionExt as _, Window},
    rust_connection::RustConnection,
};

const WIDTH: f32 = 380.;
const HEIGHT: f32 = 68.;

pub struct Notice {
    pub window: Window,
    gc: xproto::Gcontext,
    depth: u8,
    size: (u16, u16),
    ratio: f32,
    text: [String; 2],
    ctx: egui::Context,
    renderer: EguiSoftwareRender,
}

impl Notice {
    /// At the top in the middle, above everything, never with the focus.
    pub fn open(conn: &RustConnection, number: usize) -> Result<Self> {
        let screen = &conn.setup().roots[number];
        ensure!([24, 32].contains(&screen.root_depth), "too few colours");
        let area = conn.get_geometry(screen.root)?.reply()?;
        // As the desktop was told when it got its size.
        let mm = f32::from(screen.width_in_millimeters.max(1));
        let ratio = f32::from(screen.width_in_pixels) * 25.4 / mm / 96.;
        let ratio = ratio.min(f32::from(area.width) / WIDTH).clamp(0.5, 4.);
        let size = ((WIDTH * ratio) as u16, (HEIGHT * ratio) as u16);
        let window = conn.generate_id()?;
        let look = xproto::CreateWindowAux::new()
            .override_redirect(1)
            .event_mask(xproto::EventMask::BUTTON_PRESS | xproto::EventMask::EXPOSURE);
        conn.create_window(
            0,
            window,
            screen.root,
            (i32::from(area.width) - i32::from(size.0)).max(0) as i16 / 2,
            (24. * ratio) as i16,
            size.0,
            size.1,
            0,
            xproto::WindowClass::INPUT_OUTPUT,
            0,
            &look,
        )?;
        let gc = conn.generate_id()?;
        conn.create_gc(gc, window, &xproto::CreateGCAux::new())?;
        conn.map_window(window)?;
        let (ctx, renderer) = crate::page::painter();
        Ok(Self {
            window,
            gc,
            depth: screen.root_depth,
            size,
            ratio,
            text: Default::default(),
            ctx,
            renderer,
        })
    }

    pub fn say(&mut self, conn: &RustConnection, text: [String; 2]) -> Result<()> {
        if self.text != text {
            self.text = text;
            self.draw(conn)?;
        }
        Ok(())
    }

    pub fn draw(&mut self, conn: &RustConnection) -> Result<()> {
        let (width, height) = self.size;
        let size = (width.into(), height.into());
        let pixels = paint(&self.ctx, &mut self.renderer, size, self.ratio, &self.text);
        let up = xproto::ConfigureWindowAux::new().stack_mode(xproto::StackMode::ABOVE);
        conn.configure_window(self.window, &up)?;
        let row = usize::from(width) * 4;
        // A picture larger than a request goes in bands.
        let band = (conn.maximum_request_bytes() - 64) / row;
        for (i, part) in pixels.as_flattened().chunks(row * band.max(1)).enumerate() {
            conn.put_image(
                xproto::ImageFormat::Z_PIXMAP,
                self.window,
                self.gc,
                width,
                (part.len() / row) as u16,
                0,
                (i * band) as i16,
                0,
                self.depth,
                part,
            )?;
        }
        conn.flush()?;
        Ok(())
    }

    pub fn close(self, conn: &RustConnection) {
        let _ = conn.free_gc(self.gc);
        let _ = conn.destroy_window(self.window);
        let _ = conn.flush();
    }
}
