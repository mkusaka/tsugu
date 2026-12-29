//! Nonactivating, mouse-transparent preview. No speculative document edits.
use objc2::{msg_send, rc::Retained, runtime::AnyObject, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSFont, NSPanel, NSScreen, NSTextField, NSWindowStyleMask,
};
use objc2_foundation::{NSRect, NSString};

pub struct Ghost {
    panel: Retained<NSPanel>,
    anchor: NSRect,
    created: std::time::Instant,
}

fn bounds(rect: NSRect) -> [f64; 4] {
    [
        rect.origin.x,
        rect.origin.y,
        rect.size.width,
        rect.size.height,
    ]
}

fn caret(client: &AnyObject) -> NSRect {
    let mut rect = NSRect::default();
    // SAFETY: A non-composing IMKTextInput client accepts index zero and a
    // writable NSRect. Invalid geometry is rejected before display.
    unsafe {
        let _: Option<Retained<AnyObject>> =
            msg_send![client, attributesForCharacterIndex:0usize,lineHeightRectangle:&raw mut rect];
    }
    rect
}

impl Ghost {
    pub fn show(client: &AnyObject, text: &str) -> Option<Self> {
        if text.chars().any(char::is_control) || text.len() > 512 {
            return None;
        }
        let mtm = MainThreadMarker::new()?;
        let anchor = caret(client);
        if !(8.0..=100.0).contains(&anchor.size.height) || !(0.0..=4.0).contains(&anchor.size.width)
        {
            return None;
        }
        let label = NSTextField::labelWithString(&NSString::from_str(text), mtm);
        label.setTextColor(Some(&NSColor::secondaryLabelColor()));
        label.setFont(Some(&NSFont::systemFontOfSize(anchor.size.height * 0.8)));
        label.sizeToFit();
        let mut frame = label.frame();
        frame.origin = anchor.origin;
        frame.origin.y += (anchor.size.height - frame.size.height) * 0.5;
        let screens = NSScreen::screens(mtm);
        if !(0..screens.count()).any(|i| {
            tsugu_ime::fits_screen(
                bounds(frame),
                bounds(screens.objectAtIndex(i).visibleFrame()),
            )
        }) {
            return None;
        }
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            frame,
            NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        panel.setFloatingPanel(true);
        panel.setIgnoresMouseEvents(true);
        panel.setExcludedFromWindowsMenu(true);
        panel.setHasShadow(false);
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setLevel(3);
        panel.setContentView(Some(&label));
        panel.orderFrontRegardless();
        Some(Self {
            panel,
            anchor,
            created: std::time::Instant::now(),
        })
    }
    pub fn valid(&self, client: &AnyObject) -> bool {
        self.created.elapsed() < std::time::Duration::from_secs(5) && caret(client) == self.anchor
    }
}

impl Drop for Ghost {
    fn drop(&mut self) {
        self.panel.orderOut(None);
    }
}
