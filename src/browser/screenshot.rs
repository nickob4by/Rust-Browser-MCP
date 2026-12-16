use base64::Engine;
use serde_json::json;
use tokio::sync::oneshot;
use wry::WebView;

use crate::core::protocol::RpcResponse;

/// Capture the visible viewport of a WebView2 tab as a base64-encoded PNG
/// and resolve the RPC response directly in the COM completion handler (zero thread spawns).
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
    use webview2_com::CapturePreviewCompletedHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG;
    use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
    use windows::Win32::System::Com::{IStream, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET};
    use wry::WebViewExtWindows;

    let controller = webview.controller();
    let core = match unsafe { controller.CoreWebView2() } {
        Ok(c) => c,
        Err(e) => {
            let _ = reply.send(RpcResponse::err(id, format!("Failed to access CoreWebView2: {e}")));
            return;
        }
    };

    let stream: IStream = match unsafe { CreateStreamOnHGlobal(Default::default(), true) } {
        Ok(s) => s,
        Err(e) => {
            let _ = reply.send(RpcResponse::err(id, format!("Failed to allocate screenshot stream: {e}")));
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
                Err(e) => RpcResponse::err(req_id, format!("WebView2 CapturePreview failed: {e}")),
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
            let _ = tx.send(RpcResponse::err(req_id, format!("CapturePreview call failed: {e}")));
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

#[cfg(not(target_os = "windows"))]
pub fn capture_png_response(
    _webview: &WebView,
    id: String,
    _tab_id: u64,
    _url: String,
    reply: oneshot::Sender<RpcResponse>,
) {
    let _ = reply.send(RpcResponse::err(
        id,
        "Screenshots are currently supported on Windows WebView2.",
    ));
}
