use std::rc::Rc;

use adw::prelude::*;
use talk_api::SecretString;
use talk_core::Command;

use crate::i18n::gettext;
use crate::window::Dispatch;

// Login form: browser login (Login Flow v2, also SSO) first, app password as
// fallback. Errors are shown below the form and linked to the server field.
pub struct LoginPage {
    pub root: gtk::Widget,
    server: adw::EntryRow,
    login_name: adw::EntryRow,
    password: adw::PasswordEntryRow,
    form: gtk::Box,
    waiting: gtk::Box,
    error: gtk::Label,
    reopen: gtk::Button,
    page_url: std::cell::RefCell<Option<String>>,
}

impl LoginPage {
    pub fn new(send: Dispatch) -> Rc<Self> {
        let title = gtk::Label::builder()
            .label(gettext("Sign in to Nextcloud"))
            .css_classes(["title-1"])
            .wrap(true)
            .build();
        title.update_property(&[gtk::accessible::Property::Level(1)]);
        title.set_accessible_role(gtk::AccessibleRole::Heading);
        let intro = gtk::Label::builder()
            .label(gettext(
                "Enter the address of your Nextcloud server. You sign in on the server's own page in your web browser, including single sign-on.",
            ))
            .wrap(true)
            .justify(gtk::Justification::Center)
            .build();

        let server = adw::EntryRow::builder()
            .title(gettext("Server address"))
            .input_purpose(gtk::InputPurpose::Url)
            .build();
        let server_group = adw::PreferencesGroup::new();
        server_group.add(&server);

        let browser = gtk::Button::builder()
            .label(gettext("Sign in with browser"))
            .css_classes(["suggested-action", "pill"])
            .halign(gtk::Align::Center)
            .build();

        let login_name = adw::EntryRow::builder()
            .title(gettext("Login name"))
            .build();
        let password = adw::PasswordEntryRow::builder()
            .title(gettext("App password"))
            .build();
        let password_button = gtk::Button::builder()
            .label(gettext("Sign in with app password"))
            .halign(gtk::Align::End)
            .margin_top(12)
            .build();
        let manual_group = adw::PreferencesGroup::builder()
            .title(gettext("App password"))
            .description(gettext(
                "Create an app password in Nextcloud under Settings → Security.",
            ))
            .build();
        manual_group.add(&login_name);
        manual_group.add(&password);
        let manual = gtk::Box::new(gtk::Orientation::Vertical, 0);
        manual.append(&manual_group);
        manual.append(&password_button);
        let expander = gtk::Expander::builder()
            .label(gettext("Sign in with an app password instead"))
            .child(&manual)
            .build();

        let error = gtk::Label::builder()
            .css_classes(["error"])
            .wrap(true)
            .visible(false)
            .build();
        server.upcast_ref::<gtk::Widget>().update_relation(&[
            gtk::accessible::Relation::DescribedBy(&[error.upcast_ref()]),
        ]);

        let form = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .build();
        form.append(&server_group);
        form.append(&browser);
        form.append(&expander);

        let spinner = gtk::Spinner::builder().spinning(true).build();
        let waiting_label = gtk::Label::builder()
            .label(gettext(
                "Complete the sign-in in your web browser. This window continues automatically.",
            ))
            .wrap(true)
            .justify(gtk::Justification::Center)
            .build();
        let reopen = gtk::Button::builder()
            .label(gettext("Open sign-in page again"))
            .visible(false)
            .build();
        let cancel = gtk::Button::builder().label(gettext("Cancel")).build();
        let waiting_buttons = gtk::Box::builder()
            .spacing(12)
            .halign(gtk::Align::Center)
            .build();
        waiting_buttons.append(&reopen);
        waiting_buttons.append(&cancel);
        let waiting = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .visible(false)
            .build();
        waiting.append(&spinner);
        waiting.append(&waiting_label);
        waiting.append(&waiting_buttons);

        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .margin_top(36)
            .margin_bottom(36)
            .margin_start(12)
            .margin_end(12)
            .build();
        content.append(&title);
        content.append(&intro);
        content.append(&form);
        content.append(&waiting);
        content.append(&error);
        let clamp = adw::Clamp::builder()
            .maximum_size(480)
            .child(&content)
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&clamp)
            .build();
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        toolbar.set_content(Some(&scroller));

        let page = Rc::new(Self {
            root: toolbar.upcast(),
            server,
            login_name,
            password,
            form,
            waiting,
            error,
            reopen,
            page_url: std::cell::RefCell::new(None),
        });

        let start_browser = {
            let page = Rc::downgrade(&page);
            let send = send.clone();
            move || {
                let Some(page) = page.upgrade() else { return };
                let server = page.server.text().trim().to_owned();
                if server.is_empty() {
                    page.show_error(&gettext("Please enter the server address."));
                    page.server.grab_focus();
                    return;
                }
                page.set_waiting(true);
                send(Command::StartBrowserLogin { server });
            }
        };
        let start = start_browser.clone();
        browser.connect_clicked(move |_| start());
        page.server
            .connect_entry_activated(move |_| start_browser());

        let manual_login = {
            let page = Rc::downgrade(&page);
            let send = send.clone();
            move || {
                let Some(page) = page.upgrade() else { return };
                let server = page.server.text().trim().to_owned();
                let login_name = page.login_name.text().trim().to_owned();
                let password = page.password.text().to_string();
                let missing = [
                    (server.is_empty(), page.server.upcast_ref::<gtk::Widget>()),
                    (login_name.is_empty(), page.login_name.upcast_ref()),
                    (password.is_empty(), page.password.upcast_ref()),
                ]
                .into_iter()
                .find(|(empty, _)| *empty);
                if let Some((_, field)) = missing {
                    page.show_error(&gettext(
                        "Please enter server address, login name and app password.",
                    ));
                    field.grab_focus();
                    return;
                }
                page.set_waiting(true);
                send(Command::LoginWithAppPassword {
                    server,
                    login_name,
                    app_password: SecretString::new(password),
                });
            }
        };
        let manual_start = manual_login.clone();
        password_button.connect_clicked(move |_| manual_start());
        page.password
            .connect_entry_activated(move |_| manual_login());

        {
            let page = Rc::downgrade(&page);
            cancel.connect_clicked(move |_| {
                send(Command::CancelLogin);
                if let Some(page) = page.upgrade() {
                    page.set_waiting(false);
                    page.server.grab_focus();
                }
            });
        }
        {
            let weak = Rc::downgrade(&page);
            page.reopen.connect_clicked(move |button| {
                let page = &weak;
                if let Some(url) = page.upgrade().and_then(|p| p.page_url.borrow().clone()) {
                    open_uri(button, &url);
                }
            });
        }
        page
    }

    // Starting or ending a wait always drops the sign-in page of an earlier flow;
    // page_ready() sets the current one.
    fn set_waiting(&self, waiting: bool) {
        *self.page_url.borrow_mut() = None;
        self.form.set_visible(!waiting);
        self.waiting.set_visible(waiting);
        self.reopen.set_visible(false);
        if waiting {
            self.error.set_visible(false);
        }
    }

    pub fn reset(&self, reason: Option<&str>) {
        self.set_waiting(false);
        self.password.set_text("");
        match reason {
            Some(reason) => self.show_error(reason),
            None => self.error.set_visible(false),
        }
        self.server.grab_focus();
    }

    pub fn page_ready(&self, url: &str) {
        *self.page_url.borrow_mut() = Some(url.to_owned());
        self.reopen.set_visible(true);
        open_uri(&self.reopen, url);
    }

    pub fn failed(&self, message: &str) {
        self.set_waiting(false);
        *self.page_url.borrow_mut() = None;
        self.show_error(message);
        self.server.grab_focus();
    }

    fn show_error(&self, message: &str) {
        self.error.set_label(message);
        self.error.set_visible(true);
        self.error
            .announce(message, gtk::AccessibleAnnouncementPriority::High);
    }
}

// Opens the page in the default browser; through the OpenURI portal when sandboxed.
pub fn open_uri(widget: &impl IsA<gtk::Widget>, url: &str) {
    let window = widget.root().and_downcast::<gtk::Window>();
    gtk::UriLauncher::new(url).launch(window.as_ref(), gtk::gio::Cancellable::NONE, |result| {
        if let Err(error) = result {
            tracing::warn!(%error, "Link konnte nicht geöffnet werden");
        }
    });
}
