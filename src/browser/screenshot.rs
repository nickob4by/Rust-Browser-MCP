use base64::Engine;
use serde_json::json;
use tokio::sync::oneshot;
use wry::WebView;

use crate::core::protocol::RpcResponse;

/// Capture the visible viewport of a WebView2 tab as a base64-encoded PNG.
/// Prefers DevTools `Page.captureScreenshot` (which reads back the Chromium compositor
/// cleanly even on occluded/background windows or GPU-composited overlays like Drive PDF
/// previews) and falls back to `ICoreWebView2::CapturePreview` on failure.
#[cfg(target_os = "windows")]
pub fn capture_png_response(
    webview: &WebView,
    id: String,
    tab_id: u64,
    url: String,
    reply: oneshot::Sender<RpcResponse>,
) {
    use std::cell::RefCell;
    use std::rc::Rc;
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2, COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
    };
    use webview2_com::{
        CallDevToolsProtocolMethodCompletedHandler, CapturePreviewCompletedHandler,
    };
    use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
    use windows::Win32::System::Com::{IStream, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET};
    use windows_core::{w, HSTRING};
    use wry::WebViewExtWindows;

    let controller = webview.controller();
    let core = match unsafe { controller.CoreWebView2() } {
        Ok(c) => c,
        Err(e) => {
            let _ = reply.send(RpcResponse::err(
                id,
                format!("Failed to access CoreWebView2: {e}"),
            ));
            return;
        }
    };

    let reply_cell = Rc::new(RefCell::new(Some((id, reply))));
    let reply_for_cdp = reply_cell.clone();
    let core_for_fallback = core.clone();
    let url_for_cdp = url.clone();

    let cdp_handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
        move |hr, result_json| {
            if let Ok(()) = hr {
                if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&result_json) {
                    if let Some(b64) = parsed.get("data").and_then(|v| v.as_str()) {
                        if !b64.is_empty() {
                            if let Some((req_id, tx)) = reply_for_cdp.borrow_mut().take() {
                                let _ = tx.send(RpcResponse::ok(
                                    req_id,
                                    json!({
                                        "tabId": tab_id,
                                        "url": url_for_cdp,
                                        "mimeType": "image/png",
                                        "data": b64
                                    }),
                                ));
                            }
                            return Ok(());
                        }
                    }
                }
            }
            // Fall back to CapturePreview if CDP capture failed or returned empty data.
            if let Some((req_id, tx)) = reply_for_cdp.borrow_mut().take() {
                capture_via_preview(&core_for_fallback, req_id, tab_id, url_for_cdp.clone(), tx);
            }
            Ok(())
        },
    ));

    let method = w!("Page.captureScreenshot");
    let params = HSTRING::from(r#"{"format":"png"}"#);
    if unsafe { core.CallDevToolsProtocolMethod(method, &params, &cdp_handler) }.is_err() {
        if let Some((req_id, tx)) = reply_cell.borrow_mut().take() {
            capture_via_preview(&core, req_id, tab_id, url, tx);
        }
    }

    fn capture_via_preview(
        core: &ICoreWebView2,
        id: String,
        tab_id: u64,
        url: String,
        reply: oneshot::Sender<RpcResponse>,
    ) {
        let stream: IStream = match unsafe { CreateStreamOnHGlobal(Default::default(), true) } {
            Ok(s) => s,
            Err(e) => {
                let _ = reply.send(RpcResponse::err(
                    id,
                    format!("Failed to allocate screenshot stream: {e}"),
                ));
                return;
            }
        };

        let stream_clone = stream.clone();
        let reply_cell = Rc::new(RefCell::new(Some((id, reply))));
        let reply_for_cb = reply_cell.clone();

        let handler = CapturePreviewCompletedHandler::create(Box::new(move |hr| {
            if let Some((req_id, tx)) = reply_for_cb.borrow_mut().take() {
                let resp = match hr {
                    Ok(()) => match read_stream_to_base64(&stream_clone) {
                        Ok(b64) => RpcResponse::ok(
                            req_id,
                            json!({
                                "tabId": tab_id,
                                "url": url,
                                "mimeType": "image/png",
                                "data": b64
                            }),
                        ),
                        Err(e) => RpcResponse::err(req_id, e),
                    },
                    Err(e) => {
                        RpcResponse::err(req_id, format!("WebView2 CapturePreview failed: {e}"))
                    }
                };
                let _ = tx.send(resp);
            }
            Ok(())
        }));

        if let Err(e) = unsafe {
            core.CapturePreview(
                COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
                &stream,
                &handler,
            )
        } {
            if let Some((req_id, tx)) = reply_cell.borrow_mut().take() {
                let _ = tx.send(RpcResponse::err(
                    req_id,
                    format!("CapturePreview call failed: {e}"),
                ));
            }
        }
    }

    fn read_stream_to_base64(stream: &IStream) -> Result<String, String> {
        let mut stat = STATSTG::default();
        unsafe {
            stream
                .Stat(&mut stat, STATFLAG_NONAME)
                .map_err(|e| format!("IStream::Stat failed: {e}"))?;
            stream
                .Seek(0, STREAM_SEEK_SET, None)
                .map_err(|e| format!("IStream::Seek failed: {e}"))?;
        }
        let size = stat.cbSize as usize;
        let mut buf = vec![0u8; size];
        let mut read_total = 0usize;
        while read_total < size {
            let mut read_now = 0u32;
            let remaining = (size - read_total).min(u32::MAX as usize) as u32;
            unsafe {
                stream
                    .Read(
                        buf[read_total..].as_mut_ptr() as *mut _,
                        remaining,
                        Some(&mut read_now),
                    )
                    .ok()
                    .map_err(|e| format!("IStream::Read failed: {e}"))?;
            }
            if read_now == 0 {
                break;
            }
            read_total += read_now as usize;
        }
        buf.truncate(read_total);
        Ok(base64::engine::general_purpose::STANDARD.encode(&buf))
    }
}

#[cfg(target_os = "linux")]
pub fn capture_png_response(
    webview: &WebView,
    id: String,
    tab_id: u64,
    url: String,
    reply: oneshot::Sender<RpcResponse>,
) {
    use base64::Engine;
    use cairo::{Context, Format, ImageSurface};
    use gtk::prelude::WidgetExt;
    use webkit2gtk::{SnapshotOptions, SnapshotRegion, WebViewExt};
    use wry::WebViewExtUnix;

    let wk = webview.webview();
    let width = wk.allocated_width().max(1);
    let height = wk.allocated_height().max(1);
    let scale = wk.scale_factor().max(1);

    let reply_cell = std::rc::Rc::new(std::cell::RefCell::new(Some((id, reply))));
    wk.snapshot(
        SnapshotRegion::Visible,
        SnapshotOptions::NONE,
        None::<&gtk::gio::Cancellable>,
        move |res| {
            let Some((req_id, tx)) = reply_cell.borrow_mut().take() else {
                return;
            };
            let surface = match res {
                Ok(s) => s,
                Err(e) => {
                    let _ = tx.send(RpcResponse::err(
                        req_id,
                        format!("WebKitGTK snapshot failed: {e}"),
                    ));
                    return;
                }
            };

            let encode_result: Result<String, String> = (|| {
                let img = match ImageSurface::try_from(surface.clone()) {
                    Ok(img) => img,
                    Err(_) => {
                        let target = ImageSurface::create(
                            Format::ARgb32,
                            width.saturating_mul(scale),
                            height.saturating_mul(scale),
                        )
                        .map_err(|e| format!("Failed to create Cairo image surface: {e}"))?;
                        let cr = Context::new(&target)
                            .map_err(|e| format!("Failed to create Cairo context: {e}"))?;
                        cr.set_source_surface(&surface, 0.0, 0.0)
                            .map_err(|e| format!("Failed to set Cairo source surface: {e}"))?;
                        cr.paint()
                            .map_err(|e| format!("Failed to paint snapshot surface: {e}"))?;
                        target
                    }
                };

                let mut png_bytes = Vec::new();
                img.write_to_png(&mut png_bytes)
                    .map_err(|e| format!("Failed to encode screenshot as PNG: {e}"))?;
                Ok(base64::engine::general_purpose::STANDARD.encode(&png_bytes))
            })();

            match encode_result {
                Ok(b64) => {
                    let _ = tx.send(RpcResponse::ok(
                        req_id,
                        json!({
                            "tabId": tab_id,
                            "url": url,
                            "mimeType": "image/png",
                            "data": b64
                        }),
                    ));
                }
                Err(e) => {
                    let _ = tx.send(RpcResponse::err(req_id, e));
                }
            }
        },
    );
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
pub fn capture_png_response(
    _webview: &WebView,
    id: String,
    _tab_id: u64,
    _url: String,
    reply: oneshot::Sender<RpcResponse>,
) {
    let _ = reply.send(RpcResponse::err(
        id,
        "Screenshots are currently supported on Windows WebView2 and Linux WebKitGTK.",
    ));
}
