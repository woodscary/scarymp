use image::ImageFormat;
use std::io::Cursor;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::window::WindowBuilder;
use tiny_http::{Header, Response, Server};
use wry::WebViewBuilder;

const HTML_PAGE: &str = include_str!("main.html");

fn start_local_server() -> Option<(String, Server)> {
    let listener = TcpListener::bind("127.0.0.1:0").ok()?;
    let addr = listener.local_addr().ok()?;
    let server = Server::from_listener(listener, None).ok()?;
    let url = format!("http://127.0.0.1:{}/", addr.port());
    Some((url, server))
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let mut i = 0;
    while i + 2 < bytes.len() {
        let n = ((bytes[i] as u32) << 16) | ((bytes[i + 1] as u32) << 8) | (bytes[i + 2] as u32);
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(TABLE[((n >> 6) & 63) as usize] as char);
        out.push(TABLE[(n & 63) as usize] as char);
        i += 3;
    }
    let rem = bytes.len() - i;
    if rem == 1 {
        let n = (bytes[i] as u32) << 16;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push('=');
        out.push('=');
    } else if rem == 2 {
        let n = ((bytes[i] as u32) << 16) | ((bytes[i + 1] as u32) << 8);
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(TABLE[((n >> 6) & 63) as usize] as char);
        out.push('=');
    }
    out
}

fn pick_image_data_url_white_bg() -> Option<(String, String)> {
    let path = rfd::FileDialog::new()
    .add_filter("Images", &["png", "jpg", "jpeg", "webp", "bmp"])
    .pick_file()?;

    let dyn_img = image::open(&path).ok()?;
    let rgba = dyn_img.to_rgba8();
    let (width, height) = rgba.dimensions();

    let mut white_bg = image::RgbImage::new(width, height);
    for (x, y, px) in rgba.enumerate_pixels() {
        let [r, g, b, a] = px.0;
        let alpha = a as f32 / 255.0;
        let inv = 1.0 - alpha;
        let out_r = (r as f32 * alpha + 255.0 * inv).round().clamp(0.0, 255.0) as u8;
        let out_g = (g as f32 * alpha + 255.0 * inv).round().clamp(0.0, 255.0) as u8;
        let out_b = (b as f32 * alpha + 255.0 * inv).round().clamp(0.0, 255.0) as u8;
        white_bg.put_pixel(x, y, image::Rgb([out_r, out_g, out_b]));
    }

    let mut png_bytes = Vec::new();
    image::DynamicImage::ImageRgb8(white_bg)
    .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
    .ok()?;

    let label = path
    .file_name()
    .map(|n| n.to_string_lossy().into_owned())
    .unwrap_or_else(|| path.display().to_string());
    let data_url = format!("data:image/png;base64,{}", encode_base64(&png_bytes));
    Some((data_url, label))
}

fn main() {
    let Some((url, server)) = start_local_server() else {
        eprintln!("Failed to start local server for kawarp WebGL host");
        return;
    };

    std::thread::spawn(move || {
        for request in server.incoming_requests() {
            // To read main.html dynamically on each request instead of embedding at compile time,
            // replace `HTML_PAGE` below with `std::fs::read_to_string("main.html").unwrap_or_else(|e| format!("Failed to read main.html: {e}"))`.
            let mut response = Response::from_string(HTML_PAGE);
            if let Ok(header) = Header::from_bytes("Content-Type", "text/html; charset=utf-8") {
                response.add_header(header);
            }
            let _ = request.respond(response);
        }
    });

    let (_audio_stream, _audio_handle) = match rodio::OutputStream::try_default() {
        Ok((s, h)) => (Some(s), Some(h)),
        Err(_) => (None, None),
    };

    let event_loop = EventLoop::new();
    let window = WindowBuilder::new()
    .with_title("Kawarp Cover Music Player")
    .with_inner_size(tao::dpi::LogicalSize::new(1180.0, 760.0))
    .build(&event_loop)
    .expect("Failed to create window");

    let pending_js: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let pending_js_ipc = Arc::clone(&pending_js);

    let webview = WebViewBuilder::new()
    .with_url(&url)
    .with_ipc_handler(move |req| {
        let msg = req.body();
        if msg == "pick_image_white_bg" {
            if let Some((data_url, label)) = pick_image_data_url_white_bg() {
                let escaped_url = data_url.replace('\\', "\\\\").replace('"', "\\\"");
                let escaped_label = label.replace('\\', "\\\\").replace('"', "\\\"");
                let js = format!(
                    "window.__setKawarpImageDataUrl && window.__setKawarpImageDataUrl(\"{escaped_url}\", \"{escaped_label}\");"
                );
                if let Ok(mut q) = pending_js_ipc.lock() {
                    q.push(js);
                }
            }
        }
    })
    .build(&window)
    .expect("Failed to build webview");

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Poll;

        if let Ok(mut q) = pending_js.lock() {
            for script in q.drain(..) {
                let _ = webview.evaluate_script(&script);
            }
        }

        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });
}
