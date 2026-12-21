// SPDX-License-Identifier: LGPL-2.1-or-later
// SPDX-FileCopyrightText: Copyright (C) 2026 Collabora Ltd.
// Author: Denys Fedoryshchenko <denys.f@collabora.com>

//! Narrow GTK 4 / libadwaita bridge. All widgets and menus are created by
//! GtkBuilder. GLib owns the references, signals and property conversions.
//! Keep the handful of C calls here, on the GTK main thread, and check the
//! concrete GType before passing any object obtained from a UI definition.
use gio::Application;
use gio::prelude::ListModelExt;
use glib::{Object, Type, gobject_ffi::GObject, prelude::*, translate::*};
use std::{
    ffi::{CString, c_char, c_int},
    ptr,
};

type Raw = *mut GObject;

unsafe extern "C" {
    fn adw_application_new(
        id: *const c_char,
        flags: gio::ffi::GApplicationFlags,
    ) -> *mut gio::ffi::GApplication;
    fn gtk_application_set_accels_for_action(
        app: *mut gio::ffi::GApplication,
        action: *const c_char,
        accels: *const *const c_char,
    );
    fn gtk_builder_new() -> Raw;
    fn gtk_builder_add_from_string(
        builder: Raw,
        data: *const c_char,
        size: isize,
        error: *mut *mut glib::ffi::GError,
    ) -> c_int;
    fn gtk_builder_get_object(builder: Raw, id: *const c_char) -> Raw;
    fn gtk_window_present(window: Raw);
    fn gtk_widget_grab_focus(widget: Raw) -> c_int;
    fn gtk_widget_add_css_class(widget: Raw, class: *const c_char);
    fn gtk_widget_remove_css_class(widget: Raw, class: *const c_char);
    fn gtk_list_box_append(list: Raw, widget: Raw);
    fn gtk_list_box_remove(list: Raw, widget: Raw);
    fn gtk_string_list_splice(
        list: Raw,
        position: u32,
        removed: u32,
        additions: *const *const c_char,
    );
    fn gtk_css_provider_new() -> Raw;
    fn gtk_css_provider_load_from_data(provider: Raw, css: *const c_char, length: isize);
    fn gtk_style_context_add_provider_for_display(display: Raw, provider: Raw, priority: u32);
    fn gdk_display_get_default() -> Raw;
    fn adw_toast_new(title: *const c_char) -> Raw;
    fn adw_toast_overlay_add_toast(overlay: Raw, toast: Raw);
}

fn checked(object: &Object, expected: &str) -> Raw {
    assert!(
        object
            .type_()
            .is_a(Type::from_name(expected).expect("registered GType")),
        "expected {expected}, got {}",
        object.type_()
    );
    object.as_ptr()
}

pub fn application(id: &str) -> Application {
    gio::resources_register_include!("app.gresource").expect("compiled app resources");
    let id = CString::new(id).unwrap();
    // SAFETY: AdwApplication derives from GApplication and returns a full reference.
    unsafe {
        from_glib_full(adw_application_new(
            id.as_ptr(),
            gio::ffi::G_APPLICATION_FLAGS_NONE,
        ))
    }
}

pub fn accelerators(app: &Application, name: &str, keys: &[&str]) {
    checked(app.upcast_ref(), "GtkApplication");
    let action = CString::new(name).unwrap();
    let strings: Vec<_> = keys.iter().map(|s| CString::new(*s).unwrap()).collect();
    let mut keys: Vec<_> = strings.iter().map(|s| s.as_ptr()).collect();
    keys.push(ptr::null());
    // SAFETY: All C strings live until GTK has copied the null-terminated array.
    unsafe {
        gtk_application_set_accels_for_action(app.as_ptr(), action.as_ptr(), keys.as_ptr());
    }
}

pub fn install_css(css: &str) {
    // SAFETY: GTK is initialized by the application before its activation handler.
    // The display retains a reference to the provider.
    unsafe {
        let provider: Object = from_glib_full(gtk_css_provider_new());
        gtk_css_provider_load_from_data(provider.as_ptr(), css.as_ptr().cast(), css.len() as isize);
        gtk_style_context_add_provider_for_display(
            gdk_display_get_default(),
            provider.as_ptr(),
            600,
        );
    }
}

pub struct Builder(Object);

impl Builder {
    pub fn new(xml: &str) -> Self {
        // SAFETY: input is embedded markup with explicit length. GtkBuilder owns
        // the UI objects. GError, if set, is transferred to the caller.
        unsafe {
            let object: Object = from_glib_full(gtk_builder_new());
            let mut error = ptr::null_mut();
            if gtk_builder_add_from_string(
                object.as_ptr(),
                xml.as_ptr().cast(),
                xml.len() as isize,
                &mut error,
            ) == 0
            {
                let e: glib::Error = from_glib_full(error);
                panic!("Invalid embedded UI: {e}");
            }
            Self(object)
        }
    }

    pub fn get(&self, id: &str) -> Object {
        let name = CString::new(id).unwrap();
        // SAFETY: the builder is live and owns the borrowed object. Take a reference.
        let out: Option<Object> =
            unsafe { from_glib_none(gtk_builder_get_object(self.0.as_ptr(), name.as_ptr())) };
        out.unwrap_or_else(|| panic!("No widget named {id}"))
    }

    pub fn show(&self, id: &str, visible: bool) {
        self.get(id).set_property("visible", visible);
    }
    pub fn enable(&self, id: &str, enabled: bool) {
        self.get(id).set_property("sensitive", enabled);
    }
    pub fn label(&self, id: &str, value: &str) {
        self.get(id).set_property("label", value);
    }
    pub fn text(&self, id: &str) -> String {
        self.get(id).property("text")
    }
    pub fn active(&self, id: &str) -> bool {
        self.get(id).property("active")
    }

    pub fn present(&self) {
        // SAFETY: runtime-checked window, held alive for this call.
        unsafe {
            gtk_window_present(checked(&self.get("window"), "GtkWindow"));
        }
    }

    pub fn toast(&self, text: &str) {
        self.show_toast(text, None);
    }

    pub fn alert(&self, text: &str, event: u64) {
        self.show_toast(text, Some(event));
    }

    fn show_toast(&self, text: &str, event: Option<u64>) {
        // AdwToast interprets Pango markup by default, including on 1.2.
        let text = CString::new(glib::markup_escape_text(text).as_str()).unwrap();
        // SAFETY: adw_toast_new returns an owned reference.
        let toast: Object = unsafe { from_glib_full(adw_toast_new(text.as_ptr())) };
        if let Some(event) = event {
            toast.set_property("button-label", "View");
            toast.set_property("action-target", event.to_variant());
            toast.set_property("action-name", "app.review");
        }
        // SAFETY: the overlay takes ownership of the new toast's full reference.
        unsafe {
            adw_toast_overlay_add_toast(
                checked(&self.get("overlay"), "AdwToastOverlay"),
                toast.into_glib_ptr(),
            );
        }
    }
}

pub fn focus(widget: &Object) {
    // SAFETY: checked widget, borrowed for this call.
    unsafe {
        gtk_widget_grab_focus(checked(widget, "GtkWidget"));
    }
}

pub fn set_strings(list: &Object, names: &[String]) {
    let raw = checked(list, "GtkStringList");
    let count = list.downcast_ref::<gio::ListModel>().unwrap().n_items();
    let strings: Vec<_> = names
        .iter()
        .map(|name| CString::new(name.as_str()).unwrap())
        .collect();
    let mut additions: Vec<_> = strings.iter().map(|name| name.as_ptr()).collect();
    additions.push(ptr::null());
    // SAFETY: GTK copies the null-terminated array before the strings are dropped.
    unsafe { gtk_string_list_splice(raw, 0, count, additions.as_ptr()) }
}

pub fn style(widget: &Object, name: &str, enabled: bool) {
    let name = CString::new(name).unwrap();
    let widget = checked(widget, "GtkWidget");
    // SAFETY: CSS class names are copied by GTK.
    unsafe {
        if enabled {
            gtk_widget_add_css_class(widget, name.as_ptr());
        } else {
            gtk_widget_remove_css_class(widget, name.as_ptr());
        }
    }
}

pub fn list_row(list: &Object, row: &Object, add: bool) {
    let list = checked(list, "GtkListBox");
    let row = checked(row, "GtkListBoxRow");
    // SAFETY: the caller holds both references. GTK owns an additional reference
    // exactly while the row is parented to this list.
    unsafe {
        if add {
            gtk_list_box_append(list, row);
        } else {
            gtk_list_box_remove(list, row);
        }
    }
}
