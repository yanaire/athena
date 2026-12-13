use super::*;

fn ticket(form: Form, page: usize) -> Ticket {
    Ticket {
        serial: 6,
        generation: 2,
        environment: "here".into(),
        access: 3,
        project: "project".into(),
        thread: "dialog".into(),
        archived: false,
        page: Some(page),
        root: "root".into(),
        form,
    }
}

#[test]
fn switching_sections_invalidates_even_when_the_editor_is_unchanged_on_return() {
    let mut settings = Settings {
        name: "draft".into(),
        tab: 1,
        visible: true,
        ..Default::default()
    };
    let issued = ticket(
        Form::Project {
            name: "draft".into(),
            named: true,
        },
        1,
    );
    assert!(issued.editing(&settings));
    settings.form_replies.project = Some(issued);
    settings.enter_form_tab(1);
    assert!(settings.form_replies.project.is_some());
    settings.enter_form_tab(3);
    settings.tab = 3;
    settings.enter_form_tab(1);
    settings.tab = 1;
    assert!(settings.form_replies.project.is_none());
    assert_eq!(settings.name, "draft");
}

#[test]
fn existing_shortcut_reply_does_not_own_a_new_command_key_condition_or_window() {
    let mut st = Settings {
        visible: true,
        tab: 3,
        key: "ctrl+j".into(),
        command: "chat.new".into(),
        condition: "editableFocus".into(),
        ..Default::default()
    };
    let form = Form::Binding {
        key: st.key.clone(),
        command: st.command.clone(),
        condition: st.condition.clone(),
        upsert: true,
        before: 0,
    };
    let sent = ticket(form, 3);
    assert!(sent.editing(&st));
    st.condition.clear();
    assert!(!sent.editing(&st));
    st.condition = "editableFocus".into();
    st.key = "ctrl+k".into();
    assert!(!sent.editing(&st));
    st.key = "ctrl+j".into();
    st.command = "other".into();
    assert!(!sent.editing(&st));
    st.command = "chat.new".into();
    st.visible = false;
    assert!(!sent.editing(&st));
    st.form_replies.binding = Some(sent);
    st.enter_form_tab(3);
    assert!(st.form_replies.binding.is_none());
}
