//! Interactive GPUI rendering and state mutation helpers for the Settings overlay.

use std::collections::BTreeSet;
use std::path::Path;

use gpui::{Context, MouseButton, Window, div, prelude::*, px, rgb};
use openide_core::{McpTransport, PermissionLevel, Settings};

use crate::editor::EditorView;
#[cfg(feature = "standard")]
use crate::editor::ModelPicker;
use crate::overlay::OverlayMode;
use crate::settings_panel::{
    SettingsField, SettingsOverlayState, SettingsTab, add_keybinding_from_draft,
    add_mcp_server_from_draft, add_model_from_draft, add_provider_from_draft,
    create_agent_from_draft, create_skill_from_draft, delete_catalog_entry, render_pill,
};

#[cfg(feature = "standard")]
use openide_providers::{BUILTIN_PRESETS, ModelRole};

impl EditorView {
    pub(crate) fn open_settings_overlay(
        &mut self,
        tab: SettingsTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle);
        let mut state = SettingsOverlayState::new(&self.settings, self.project_root.as_deref());
        state.tab = tab;
        self.overlay = OverlayMode::Settings(Box::new(state));
        cx.notify();
    }

    pub(crate) fn focus_settings_field(&mut self, field: SettingsField, cx: &mut Context<Self>) {
        if let OverlayMode::Settings(state) = &mut self.overlay {
            state.active_field = Some(field);
            cx.notify();
        }
    }

    fn update_settings_state(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Settings, &mut SettingsOverlayState, Option<&Path>),
    ) {
        let root = self.project_root.as_deref();
        if let OverlayMode::Settings(state) = &mut self.overlay {
            f(&mut self.settings, state, root);
        }
        #[cfg(feature = "standard")]
        self.models.sync_from_settings(&self.settings);
        cx.notify();
    }

    fn save_settings_target(&mut self, to_project: bool, cx: &mut Context<Self>) {
        let path = if to_project {
            self.project_root
                .as_deref()
                .map(Settings::project_config_path)
        } else {
            Settings::user_config_path()
        };
        let Some(target) = path else {
            self.set_settings_note("No target config path available", cx);
            return;
        };
        match self.settings.save_to_path(&target) {
            Ok(()) => {
                crate::editor::bind_editor_keys(cx, &self.settings.keybindings);
                self.set_settings_note(&format!("Saved settings to {}", target.display()), cx);
            }
            Err(err) => {
                self.set_settings_note(&format!("Save failed: {err}"), cx);
            }
        }
    }

    fn set_settings_note(&mut self, note: &str, cx: &mut Context<Self>) {
        self.status_message = note.to_string();
        if let OverlayMode::Settings(state) = &mut self.overlay {
            state.status_note = Some(note.to_string());
        }
        cx.notify();
    }

    fn setting_input(
        &self,
        field: SettingsField,
        label: &str,
        value: &str,
        placeholder: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.render_input_inner(field, (label, value, placeholder, false), cx)
    }

    #[cfg(feature = "standard")]
    fn setting_secret_input(
        &self,
        field: SettingsField,
        label: &str,
        value: &str,
        placeholder: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.render_input_inner(field, (label, value, placeholder, true), cx)
    }

    fn render_input_inner(
        &self,
        field: SettingsField,
        (label, value, placeholder, masked): (&str, &str, &str, bool),
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let focused =
            matches!(&self.overlay, OverlayMode::Settings(st) if st.active_field == Some(field));
        let display = if value.is_empty() {
            placeholder.to_string()
        } else if masked {
            "*".repeat(value.chars().count())
        } else {
            value.to_string()
        };

        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(theme.muted))
                    .child(label.to_string()),
            )
            .child(
                div()
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(4.0))
                    .bg(rgb(theme.bg))
                    .border_1()
                    .border_color(if focused {
                        rgb(theme.accent)
                    } else {
                        rgb(theme.border)
                    })
                    .text_size(px(12.0))
                    .text_color(if value.is_empty() {
                        rgb(theme.muted)
                    } else {
                        rgb(theme.text)
                    })
                    .hover(|s| s.cursor_text())
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |this, _, _window: &mut Window, cx| {
                            this.focus_settings_field(field, cx);
                        }),
                    )
                    .child(display),
            )
    }

    pub(crate) fn render_settings_overlay(
        &self,
        state: &SettingsOverlayState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let has_project = self.project_root.is_some();

        let mut header_actions =
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(render_pill(theme, "Save User", true, cx, |this, _, cx| {
                    this.save_settings_target(false, cx);
                }));

        if has_project {
            header_actions = header_actions.child(render_pill(
                theme,
                "Save Project",
                false,
                cx,
                |this, _, cx| {
                    this.save_settings_target(true, cx);
                },
            ));
        }

        header_actions = header_actions
            .child(render_pill(
                theme,
                "Raw config.toml",
                false,
                cx,
                |this, window, cx| {
                    this.overlay = OverlayMode::None;
                    this.open_raw_settings(window, cx);
                },
            ))
            .child(render_pill(theme, "Close", false, cx, |this, _, cx| {
                this.overlay = OverlayMode::None;
                cx.notify();
            }));

        let mut tabs_row = div().flex().flex_row().items_center().gap(px(6.0));
        for &tab in SettingsTab::ALL {
            let active = state.tab == tab;
            tabs_row = tabs_row.child(render_pill(
                theme,
                tab.label(),
                active,
                cx,
                move |this, _, cx| {
                    this.update_settings_state(cx, |_, s, _| {
                        s.tab = tab;
                        s.active_field = None;
                    });
                },
            ));
        }

        let body: gpui::AnyElement = match state.tab {
            SettingsTab::General => self.render_settings_general(state, cx).into_any_element(),
            SettingsTab::Models => self.render_settings_models(state, cx).into_any_element(),
            SettingsTab::Agents => self.render_settings_agents(state, cx).into_any_element(),
            SettingsTab::Skills => self.render_settings_skills(state, cx).into_any_element(),
            SettingsTab::Mcp => self.render_settings_mcp(state, cx).into_any_element(),
        };

        div()
            .absolute()
            .top(px(42.0))
            .left(px(120.0))
            .w(px(820.0))
            .max_h(px(700.0))
            .overflow_hidden()
            .bg(rgb(theme.surface))
            .border_1()
            .border_color(rgb(theme.accent))
            .rounded(px(8.0))
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(14.0))
                            .text_color(rgb(theme.text))
                            .child("Settings & Configuration (Tab switches tab, Esc closes)"),
                    )
                    .child(header_actions),
            )
            .child(tabs_row)
            .children(state.status_note.as_ref().map(|note| {
                div()
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(4.0))
                    .bg(rgb(theme.element))
                    .text_size(px(11.0))
                    .text_color(rgb(theme.accent))
                    .child(note.clone())
            }))
            .child(div().flex().flex_col().gap(px(8.0)).child(body))
    }

    fn render_settings_general(
        &self,
        state: &SettingsOverlayState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let s = &self.settings;

        let mut theme_pills = div().flex().flex_row().items_center().gap(px(6.0)).child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(theme.muted))
                .child("Theme:"),
        );
        for name in ["openide-dark", "openide-light", "nord-dark"] {
            let active = s.theme == name;
            theme_pills =
                theme_pills.child(render_pill(theme, name, active, cx, move |this, _, cx| {
                    this.apply_theme(name, cx);
                }));
        }

        let metrics_row = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(format!("Font {:.0}px", s.font_size))
                    .child(render_pill(theme, "-", false, cx, |this, _, cx| {
                        this.update_settings_state(cx, |cfg, _, _| {
                            cfg.font_size = (cfg.font_size - 1.0).max(8.0);
                        });
                    }))
                    .child(render_pill(theme, "+", false, cx, |this, _, cx| {
                        this.update_settings_state(cx, |cfg, _, _| {
                            cfg.font_size = (cfg.font_size + 1.0).min(48.0);
                        });
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(format!("Line {:.0}px", s.line_height))
                    .child(render_pill(theme, "-", false, cx, |this, _, cx| {
                        this.update_settings_state(cx, |cfg, _, _| {
                            cfg.line_height = (cfg.line_height - 1.0).max(12.0);
                        });
                    }))
                    .child(render_pill(theme, "+", false, cx, |this, _, cx| {
                        this.update_settings_state(cx, |cfg, _, _| {
                            cfg.line_height = (cfg.line_height + 1.0).min(72.0);
                        });
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(format!("Tab {}ch", s.tab_size))
                    .child(render_pill(theme, "-", false, cx, |this, _, cx| {
                        this.update_settings_state(cx, |cfg, _, _| {
                            cfg.tab_size = cfg.tab_size.saturating_sub(1).max(1);
                        });
                    }))
                    .child(render_pill(theme, "+", false, cx, |this, _, cx| {
                        this.update_settings_state(cx, |cfg, _, _| {
                            cfg.tab_size = (cfg.tab_size + 1).min(16);
                        });
                    })),
            )
            .child(render_pill(
                theme,
                if s.insert_spaces {
                    "Spaces: ON"
                } else {
                    "Spaces: OFF"
                },
                s.insert_spaces,
                cx,
                |this, _, cx| {
                    this.update_settings_state(cx, |cfg, _, _| {
                        cfg.insert_spaces = !cfg.insert_spaces;
                    });
                },
            ))
            .child(render_pill(
                theme,
                if s.show_line_numbers {
                    "Line Numbers: ON"
                } else {
                    "Line Numbers: OFF"
                },
                s.show_line_numbers,
                cx,
                |this, _, cx| {
                    this.update_settings_state(cx, |cfg, _, _| {
                        cfg.show_line_numbers = !cfg.show_line_numbers;
                    });
                },
            ));

        let keybindings_snapshot = s.keybindings.clone();
        let mut keybinds_list = div().flex().flex_col().gap(px(4.0)).child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(theme.text))
                .child(format!(
                    "Custom Keybindings ({})",
                    keybindings_snapshot.len()
                )),
        );
        for (idx, kb) in keybindings_snapshot.iter().take(6).enumerate() {
            keybinds_list = keybinds_list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .bg(rgb(theme.bg))
                    .text_size(px(11.0))
                    .child(format!("{} -> {}", kb.key, kb.command))
                    .child(render_pill(
                        theme,
                        "Remove",
                        false,
                        cx,
                        move |this, _, cx| {
                            this.update_settings_state(cx, |cfg, _, _| {
                                if idx < cfg.keybindings.len() {
                                    cfg.keybindings.remove(idx);
                                }
                            });
                        },
                    )),
            );
        }

        let add_keybind_row = div()
            .flex()
            .flex_row()
            .items_end()
            .gap(px(8.0))
            .child(div().w(px(180.0)).child(self.setting_input(
                SettingsField::KeybindKey,
                "Keystroke",
                &state.keybind_key,
                "ctrl-d",
                cx,
            )))
            .child(div().flex_1().child(self.setting_input(
                SettingsField::KeybindCommand,
                "Command ID",
                &state.keybind_command,
                "add_cursor_below",
                cx,
            )))
            .child(render_pill(
                theme,
                "+ Add Keybinding",
                true,
                cx,
                |this, _, cx| {
                    this.update_settings_state(cx, |cfg, st, _| {
                        match add_keybinding_from_draft(cfg, st) {
                            Ok(msg) => st.status_note = Some(msg),
                            Err(err) => st.status_note = Some(err),
                        }
                    });
                },
            ));

        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .text_size(px(12.0))
            .child(theme_pills)
            .child(metrics_row)
            .child(keybinds_list)
            .child(add_keybind_row)
    }

    fn render_settings_models(
        &self,
        state: &SettingsOverlayState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let provider_ids: BTreeSet<String> = self.settings.providers.keys().cloned().collect();
        #[cfg(feature = "standard")]
        let provider_ids = {
            let mut ids = provider_ids;
            for preset in BUILTIN_PRESETS {
                ids.insert(preset.id.to_string());
            }
            ids
        };

        let mut providers_section = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(theme.text))
                            .child("Configured Providers & Credentials"),
                    )
                    .child({
                        #[cfg(feature = "standard")]
                        {
                            render_pill(theme, "Open Role Picker", true, cx, |this, window, cx| {
                                this.open_model_picker(&ModelPicker, window, cx);
                            })
                            .into_any_element()
                        }
                        #[cfg(not(feature = "standard"))]
                        {
                            div()
                                .text_size(px(11.0))
                                .text_color(rgb(theme.muted))
                                .child("Lite edition (build with `standard` for live provider/keychain calls)")
                                .into_any_element()
                        }
                    }),
            );
        for id in provider_ids.into_iter().take(7) {
            let entry = self
                .settings
                .providers
                .get(&id)
                .cloned()
                .unwrap_or_default();
            let enabled = entry.enabled;
            let url_hint = entry
                .base_url
                .clone()
                .unwrap_or_else(|| "preset default".to_string());
            #[cfg(feature = "standard")]
            let badge = self.models.provider_credential_badge(&id);
            #[cfg(not(feature = "standard"))]
            let badge = "config";
            let toggle_id = id.clone();
            let key_id = id.clone();

            let row = div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(4.0))
                .bg(rgb(theme.bg))
                .text_size(px(11.0))
                .child(format!("{id} · {url_hint} · [{badge}]"));

            let actions = div().flex().flex_row().gap(px(4.0)).child(render_pill(
                theme,
                if enabled { "Enabled" } else { "Disabled" },
                enabled,
                cx,
                move |this, _, cx| {
                    let pid = toggle_id.clone();
                    this.update_settings_state(cx, move |cfg, _, _| {
                        let target = cfg.providers.entry(pid).or_default();
                        target.enabled = !target.enabled;
                    });
                },
            ));

            #[cfg(feature = "standard")]
            let actions = actions.child(render_pill(
                theme,
                "Set Key",
                false,
                cx,
                move |this, _, cx| {
                    let pid = key_id.clone();
                    this.update_settings_state(cx, move |_, st, _| {
                        st.key_target_provider = Some(pid);
                        st.key_secret_buf.clear();
                        st.active_field = Some(SettingsField::ProviderKeySecret);
                    });
                },
            ));
            #[cfg(not(feature = "standard"))]
            let _ = key_id;

            let row = row.child(actions);
            providers_section = providers_section.child(row);
        }

        #[allow(unused_mut)]
        let mut key_entry_box: Option<gpui::AnyElement> = None;
        #[cfg(feature = "standard")]
        if let Some(target) = &state.key_target_provider {
            let pid = target.clone();
            key_entry_box = Some(
                div()
                    .flex()
                    .flex_row()
                    .items_end()
                    .gap(px(8.0))
                    .child(div().flex_1().child(self.setting_secret_input(
                        SettingsField::ProviderKeySecret,
                        &format!("OS Keychain API Key for `{pid}` (empty clears)"),
                        &state.key_secret_buf,
                        "Paste secret key...",
                        cx,
                    )))
                    .child(render_pill(
                        theme,
                        "Save Key",
                        true,
                        cx,
                        move |this, _, cx| {
                            let target_id = pid.clone();
                            let raw = match &this.overlay {
                                OverlayMode::Settings(st) => st.key_secret_buf.clone(),
                                _ => String::new(),
                            };
                            let res = this.models.store_api_key(&target_id, &raw);
                            this.update_settings_state(cx, move |_, st, _| {
                                st.key_target_provider = None;
                                st.key_secret_buf.clear();
                                st.active_field = None;
                                st.status_note = Some(match res {
                                    Ok(()) => format!("Updated OS keychain key for `{target_id}`"),
                                    Err(err) => format!("Keychain error: {err}"),
                                });
                            });
                        },
                    ))
                    .into_any_element(),
            );
        }

        let add_provider_row = div()
            .flex()
            .flex_row()
            .items_end()
            .gap(px(6.0))
            .child(div().w(px(120.0)).child(self.setting_input(
                SettingsField::ProviderId,
                "New Provider ID",
                &state.provider_id,
                "local-vllm",
                cx,
            )))
            .child(render_pill(
                theme,
                state.provider_kind_str(),
                false,
                cx,
                |this, _, cx| {
                    this.update_settings_state(cx, |_, st, _| {
                        st.provider_kind_idx = (st.provider_kind_idx + 1) % 3;
                    });
                },
            ))
            .child(div().flex_1().child(self.setting_input(
                SettingsField::ProviderBaseUrl,
                "Base URL",
                &state.provider_base_url,
                "http://localhost:8000/v1",
                cx,
            )))
            .child(div().w(px(130.0)).child(self.setting_input(
                SettingsField::ProviderApiKeyEnv,
                "API Key Env Var",
                &state.provider_api_key_env,
                "VLLM_API_KEY",
                cx,
            )))
            .child(render_pill(
                theme,
                "+ Add Provider",
                true,
                cx,
                |this, _, cx| {
                    this.update_settings_state(cx, |cfg, st, _| {
                        match add_provider_from_draft(cfg, st) {
                            Ok(msg) => st.status_note = Some(msg),
                            Err(err) => st.status_note = Some(err),
                        }
                    });
                },
            ));

        let custom_models_snapshot = self.settings.models.clone();
        let mut custom_models_list = div().flex().flex_col().gap(px(3.0)).child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(theme.text))
                .child(format!("Custom Models ({})", custom_models_snapshot.len())),
        );
        for (idx, m) in custom_models_snapshot.iter().take(4).enumerate() {
            custom_models_list = custom_models_list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .bg(rgb(theme.bg))
                    .text_size(px(11.0))
                    .child(format!(
                        "{}/{} · {} ctx · tools:{} reasoning:{}",
                        m.provider,
                        m.id,
                        m.context_window
                            .map(|c| c.to_string())
                            .unwrap_or_else(|| "-".to_string()),
                        m.tools,
                        m.reasoning
                    ))
                    .child(render_pill(
                        theme,
                        "Remove",
                        false,
                        cx,
                        move |this, _, cx| {
                            this.update_settings_state(cx, |cfg, _, _| {
                                if idx < cfg.models.len() {
                                    cfg.models.remove(idx);
                                }
                            });
                        },
                    )),
            );
        }

        let add_model_row = div()
            .flex()
            .flex_row()
            .items_end()
            .gap(px(6.0))
            .child(div().w(px(110.0)).child(self.setting_input(
                SettingsField::ModelProvider,
                "Model Provider",
                &state.model_provider,
                "ollama",
                cx,
            )))
            .child(div().w(px(170.0)).child(self.setting_input(
                SettingsField::ModelId,
                "Model ID",
                &state.model_id,
                "qwen3-coder:30b",
                cx,
            )))
            .child(div().flex_1().child(self.setting_input(
                SettingsField::ModelDisplayName,
                "Display Name",
                &state.model_display_name,
                "Qwen 3 Coder",
                cx,
            )))
            .child(div().w(px(85.0)).child(self.setting_input(
                SettingsField::ModelContextWindow,
                "Context",
                &state.model_context_window,
                "32768",
                cx,
            )))
            .child(render_pill(
                theme,
                "tools",
                state.model_tools,
                cx,
                |this, _, cx| {
                    this.update_settings_state(cx, |_, st, _| st.model_tools = !st.model_tools);
                },
            ))
            .child(render_pill(
                theme,
                "think",
                state.model_reasoning,
                cx,
                |this, _, cx| {
                    this.update_settings_state(cx, |_, st, _| {
                        st.model_reasoning = !st.model_reasoning;
                    });
                },
            ))
            .child(render_pill(
                theme,
                "+ Add Model",
                true,
                cx,
                |this, _, cx| {
                    this.update_settings_state(cx, |cfg, st, _| {
                        match add_model_from_draft(cfg, st) {
                            Ok(entry) => {
                                st.status_note =
                                    Some(format!("Added model `{}/{}`", entry.provider, entry.id));
                            }
                            Err(err) => st.status_note = Some(err),
                        }
                    });
                },
            ));

        #[cfg(feature = "standard")]
        let roles_summary = div()
            .text_size(px(11.0))
            .text_color(rgb(theme.muted))
            .child(
                ModelRole::all()
                    .iter()
                    .map(|role| {
                        let sel = self
                            .models
                            .role_selection(*role)
                            .map(|r| format!("{}/{}", r.provider, r.model))
                            .unwrap_or_else(|| "unset".to_string());
                        format!("{}: {sel}", role.as_str())
                    })
                    .collect::<Vec<_>>()
                    .join("  |  "),
            );
        #[cfg(not(feature = "standard"))]
        let roles_summary = div()
            .text_size(px(11.0))
            .text_color(rgb(theme.muted))
            .child(format!(
                "Configured roles in TOML: {}",
                self.settings.roles.len()
            ));

        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(roles_summary)
            .child(providers_section)
            .children(key_entry_box)
            .child(add_provider_row)
            .child(custom_models_list)
            .child(add_model_row)
    }

    fn render_settings_agents(
        &self,
        state: &SettingsOverlayState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let agent_cfg = &self.settings.agent;

        let policy_row = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child("Permission:")
            .child(render_pill(
                theme,
                "Read-only",
                agent_cfg.default_permission == PermissionLevel::ReadOnly,
                cx,
                |this, _, cx| {
                    this.update_settings_state(cx, |cfg, _, _| {
                        cfg.agent.default_permission = PermissionLevel::ReadOnly;
                    });
                },
            ))
            .child(render_pill(
                theme,
                "Ask-first",
                agent_cfg.default_permission == PermissionLevel::AskFirst,
                cx,
                |this, _, cx| {
                    this.update_settings_state(cx, |cfg, _, _| {
                        cfg.agent.default_permission = PermissionLevel::AskFirst;
                    });
                },
            ))
            .child(render_pill(
                theme,
                "Autonomous",
                agent_cfg.default_permission == PermissionLevel::Autonomous,
                cx,
                |this, _, cx| {
                    this.update_settings_state(cx, |cfg, _, _| {
                        cfg.agent.default_permission = PermissionLevel::Autonomous;
                    });
                },
            ))
            .child(render_pill(
                theme,
                if agent_cfg.auto_checkpoint {
                    "Auto-Checkpoint: ON"
                } else {
                    "Auto-Checkpoint: OFF"
                },
                agent_cfg.auto_checkpoint,
                cx,
                |this, _, cx| {
                    this.update_settings_state(cx, |cfg, _, _| {
                        cfg.agent.auto_checkpoint = !cfg.agent.auto_checkpoint;
                    });
                },
            ))
            .child(format!("Max steps: {}", agent_cfg.max_steps))
            .child(render_pill(theme, "-", false, cx, |this, _, cx| {
                this.update_settings_state(cx, |cfg, _, _| {
                    cfg.agent.max_steps = cfg.agent.max_steps.saturating_sub(4).max(1);
                });
            }))
            .child(render_pill(theme, "+", false, cx, |this, _, cx| {
                this.update_settings_state(cx, |cfg, _, _| {
                    cfg.agent.max_steps = (cfg.agent.max_steps + 4).min(200);
                });
            }));

        let cmd_rules_row = div()
            .flex()
            .flex_row()
            .items_end()
            .gap(px(6.0))
            .child(div().flex_1().child(self.setting_input(
                SettingsField::AgentAllowCmd,
                &format!("Allow Cmds ({})", agent_cfg.allow_commands.join(", ")),
                &state.agent_allow_cmd,
                "cargo test",
                cx,
            )))
            .child(render_pill(theme, "+ Allow", false, cx, |this, _, cx| {
                this.update_settings_state(cx, |cfg, st, _| {
                    let v = st.agent_allow_cmd.trim().to_string();
                    if !v.is_empty() && !cfg.agent.allow_commands.contains(&v) {
                        cfg.agent.allow_commands.push(v);
                        st.agent_allow_cmd.clear();
                    }
                });
            }))
            .child(div().flex_1().child(self.setting_input(
                SettingsField::AgentDenyCmd,
                &format!("Deny Cmds ({})", agent_cfg.deny_commands.join(", ")),
                &state.agent_deny_cmd,
                "rm -rf",
                cx,
            )))
            .child(render_pill(theme, "+ Deny", false, cx, |this, _, cx| {
                this.update_settings_state(cx, |cfg, st, _| {
                    let v = st.agent_deny_cmd.trim().to_string();
                    if !v.is_empty() && !cfg.agent.deny_commands.contains(&v) {
                        cfg.agent.deny_commands.push(v);
                        st.agent_deny_cmd.clear();
                    }
                });
            }));

        let default_agent_name = agent_cfg.default_agent.clone();
        let mut discovered_list = div().flex().flex_col().gap(px(3.0)).child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(theme.text))
                .child(format!(
                    "Saved Agent Profiles (default: `{}`) · {}",
                    default_agent_name,
                    state.discovered_agents.len()
                )),
        );
        for item in state.discovered_agents.iter().take(4) {
            let is_default = default_agent_name == item.doc.id;
            let use_id = item.doc.id.clone();
            let open_path = item.path.clone();
            let del_path = item.path.clone();

            discovered_list = discovered_list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .bg(rgb(theme.bg))
                    .text_size(px(11.0))
                    .child(format!(
                        "[{}] {} ({}) — {}",
                        item.scope.as_str(),
                        item.doc.name,
                        item.doc.id,
                        item.doc.description
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(4.0))
                            .child(render_pill(
                                theme,
                                if is_default { "Active" } else { "Use" },
                                is_default,
                                cx,
                                move |this, _, cx| {
                                    let id = use_id.clone();
                                    this.update_settings_state(cx, move |cfg, _, _| {
                                        cfg.agent.default_agent = id;
                                    });
                                },
                            ))
                            .child(render_pill(
                                theme,
                                "Edit .md",
                                false,
                                cx,
                                move |this, window, cx| {
                                    this.overlay = OverlayMode::None;
                                    this.open_path_in_tab(
                                        open_path.clone(),
                                        None,
                                        None,
                                        window.window_handle(),
                                        cx,
                                    );
                                },
                            ))
                            .child(render_pill(
                                theme,
                                "Delete",
                                false,
                                cx,
                                move |this, _, cx| {
                                    let p = del_path.clone();
                                    this.update_settings_state(cx, move |cfg, st, root| {
                                        match delete_catalog_entry(&p) {
                                            Ok(()) => {
                                                st.refresh_catalog(cfg, root);
                                                st.status_note =
                                                    Some("Deleted agent profile".to_string());
                                            }
                                            Err(err) => st.status_note = Some(err),
                                        }
                                    });
                                },
                            )),
                    ),
            );
        }

        let builder = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .p(px(8.0))
            .rounded(px(6.0))
            .bg(rgb(theme.bg))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child("Create New Agent (.md with YAML frontmatter)")
                    .child(render_pill(
                        theme,
                        if state.new_agent_project_scope {
                            "Scope: Project .openide/agents"
                        } else {
                            "Scope: Global ~/.config/openide/agents"
                        },
                        state.new_agent_project_scope,
                        cx,
                        |this, _, cx| {
                            this.update_settings_state(cx, |_, st, _| {
                                st.new_agent_project_scope = !st.new_agent_project_scope;
                            });
                        },
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(6.0))
                    .child(div().w(px(160.0)).child(self.setting_input(
                        SettingsField::NewAgentName,
                        "Agent Name",
                        &state.new_agent_name,
                        "Rust Reviewer",
                        cx,
                    )))
                    .child(div().flex_1().child(self.setting_input(
                        SettingsField::NewAgentDescription,
                        "Description",
                        &state.new_agent_description,
                        "Audits Rust code for safety and tests",
                        cx,
                    )))
                    .child(div().w(px(180.0)).child(self.setting_input(
                        SettingsField::NewAgentModel,
                        "Model (optional)",
                        &state.new_agent_model,
                        "anthropic/claude-sonnet-4",
                        cx,
                    ))),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_end()
                    .gap(px(6.0))
                    .child(div().flex_1().child(self.setting_input(
                        SettingsField::NewAgentTools,
                        "Tools (comma separated)",
                        &state.new_agent_tools,
                        "read_file, list_dir, search, edit",
                        cx,
                    )))
                    .child(render_pill(
                        theme,
                        match state.new_agent_permission {
                            PermissionLevel::ReadOnly => "Tier: Read-only",
                            PermissionLevel::AskFirst => "Tier: Ask-first",
                            PermissionLevel::Autonomous => "Tier: Autonomous",
                        },
                        false,
                        cx,
                        |this, _, cx| {
                            this.update_settings_state(cx, |_, st, _| {
                                st.new_agent_permission = match st.new_agent_permission {
                                    PermissionLevel::ReadOnly => PermissionLevel::AskFirst,
                                    PermissionLevel::AskFirst => PermissionLevel::Autonomous,
                                    PermissionLevel::Autonomous => PermissionLevel::ReadOnly,
                                };
                            });
                        },
                    ))
                    .child(render_pill(
                        theme,
                        "+ Create Agent",
                        true,
                        cx,
                        |this, _, cx| {
                            this.update_settings_state(cx, |cfg, st, root| {
                                match create_agent_from_draft(st, root) {
                                    Ok(path) => {
                                        st.refresh_catalog(cfg, root);
                                        st.status_note =
                                            Some(format!("Created agent {}", path.display()));
                                    }
                                    Err(err) => st.status_note = Some(err),
                                }
                            });
                        },
                    )),
            )
            .child(self.setting_input(
                SettingsField::NewAgentPrompt,
                "System Prompt / Instructions (Enter adds newline)",
                &state.new_agent_prompt,
                "You review diffs strictly and run cargo test...",
                cx,
            ));

        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .text_size(px(12.0))
            .child(policy_row)
            .child(cmd_rules_row)
            .child(discovered_list)
            .child(builder)
    }

    fn render_settings_skills(
        &self,
        state: &SettingsOverlayState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;

        let extra_paths_row = div()
            .flex()
            .flex_row()
            .items_end()
            .gap(px(6.0))
            .child(div().flex_1().child(self.setting_input(
                SettingsField::SkillExtraPath,
                &format!(
                    "Extra Skill Paths ({})",
                    if self.settings.skills.extra_paths.is_empty() {
                        "none".to_string()
                    } else {
                        self.settings.skills.extra_paths.join(", ")
                    }
                ),
                &state.skill_extra_path,
                "./team-skills",
                cx,
            )))
            .child(render_pill(
                theme,
                "+ Add Path",
                false,
                cx,
                |this, _, cx| {
                    this.update_settings_state(cx, |cfg, st, root| {
                        let p = st.skill_extra_path.trim().to_string();
                        if !p.is_empty() && !cfg.skills.extra_paths.contains(&p) {
                            cfg.skills.extra_paths.push(p);
                            st.skill_extra_path.clear();
                            st.refresh_catalog(cfg, root);
                        }
                    });
                },
            ));

        let disabled_skills = self.settings.skills.disabled.clone();
        let mut skills_list = div().flex().flex_col().gap(px(3.0)).child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(theme.text))
                .child(format!(
                    "Discovered Skills ({})",
                    state.discovered_skills.len()
                )),
        );
        for skill in state.discovered_skills.iter().take(5) {
            let disabled = disabled_skills.contains(&skill.doc.id);
            let toggle_id = skill.doc.id.clone();
            let open_path = skill.path.clone();
            let del_path = skill.path.clone();

            skills_list = skills_list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .bg(rgb(theme.bg))
                    .text_size(px(11.0))
                    .child(format!(
                        "[{}] {} ({}) — {}",
                        skill.scope.as_str(),
                        skill.doc.name,
                        skill.doc.id,
                        skill.doc.description
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(4.0))
                            .child(render_pill(
                                theme,
                                if disabled { "Disabled" } else { "Enabled" },
                                !disabled,
                                cx,
                                move |this, _, cx| {
                                    let id = toggle_id.clone();
                                    this.update_settings_state(cx, move |cfg, _, _| {
                                        if let Some(pos) =
                                            cfg.skills.disabled.iter().position(|s| s == &id)
                                        {
                                            cfg.skills.disabled.remove(pos);
                                        } else {
                                            cfg.skills.disabled.push(id);
                                        }
                                    });
                                },
                            ))
                            .child(render_pill(
                                theme,
                                "Edit SKILL.md",
                                false,
                                cx,
                                move |this, window, cx| {
                                    this.overlay = OverlayMode::None;
                                    this.open_path_in_tab(
                                        open_path.clone(),
                                        None,
                                        None,
                                        window.window_handle(),
                                        cx,
                                    );
                                },
                            ))
                            .child(render_pill(
                                theme,
                                "Delete",
                                false,
                                cx,
                                move |this, _, cx| {
                                    let p = del_path.clone();
                                    this.update_settings_state(cx, move |cfg, st, root| {
                                        match delete_catalog_entry(&p) {
                                            Ok(()) => {
                                                st.refresh_catalog(cfg, root);
                                                st.status_note = Some("Deleted skill".to_string());
                                            }
                                            Err(err) => st.status_note = Some(err),
                                        }
                                    });
                                },
                            )),
                    ),
            );
        }

        let builder = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .p(px(8.0))
            .rounded(px(6.0))
            .bg(rgb(theme.bg))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child("Create New Skill (SKILL.md)")
                    .child(render_pill(
                        theme,
                        if state.new_skill_project_scope {
                            "Scope: Project .openide/skills"
                        } else {
                            "Scope: Global ~/.config/openide/skills"
                        },
                        state.new_skill_project_scope,
                        cx,
                        |this, _, cx| {
                            this.update_settings_state(cx, |_, st, _| {
                                st.new_skill_project_scope = !st.new_skill_project_scope;
                            });
                        },
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_end()
                    .gap(px(6.0))
                    .child(div().w(px(180.0)).child(self.setting_input(
                        SettingsField::NewSkillName,
                        "Skill Name",
                        &state.new_skill_name,
                        "cargo-verify",
                        cx,
                    )))
                    .child(div().flex_1().child(self.setting_input(
                        SettingsField::NewSkillDescription,
                        "Description",
                        &state.new_skill_description,
                        "Run formatting, clippy, and tests before commit",
                        cx,
                    )))
                    .child(render_pill(
                        theme,
                        "+ Create Skill",
                        true,
                        cx,
                        |this, _, cx| {
                            this.update_settings_state(cx, |cfg, st, root| {
                                match create_skill_from_draft(st, root) {
                                    Ok(path) => {
                                        st.refresh_catalog(cfg, root);
                                        st.status_note =
                                            Some(format!("Created skill {}", path.display()));
                                    }
                                    Err(err) => st.status_note = Some(err),
                                }
                            });
                        },
                    )),
            )
            .child(self.setting_input(
                SettingsField::NewSkillInstructions,
                "Skill Instructions (Markdown, Enter adds newline)",
                &state.new_skill_instructions,
                "1. Run cargo fmt --check...",
                cx,
            ));

        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .text_size(px(12.0))
            .child(extra_paths_row)
            .child(skills_list)
            .child(builder)
    }

    fn render_settings_mcp(
        &self,
        state: &SettingsOverlayState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let mcp = &self.settings.mcp;

        let globals = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(render_pill(
                theme,
                if mcp.enable_editor_server {
                    "Editor MCP Server: ON"
                } else {
                    "Editor MCP Server: OFF"
                },
                mcp.enable_editor_server,
                cx,
                |this, _, cx| {
                    this.update_settings_state(cx, |cfg, _, _| {
                        cfg.mcp.enable_editor_server = !cfg.mcp.enable_editor_server;
                    });
                },
            ))
            .child(render_pill(
                theme,
                if mcp.require_tool_approval {
                    "Tool Approval: Required"
                } else {
                    "Tool Approval: Auto"
                },
                mcp.require_tool_approval,
                cx,
                |this, _, cx| {
                    this.update_settings_state(cx, |cfg, _, _| {
                        cfg.mcp.require_tool_approval = !cfg.mcp.require_tool_approval;
                    });
                },
            ));

        let servers_snapshot: Vec<_> = mcp
            .servers
            .iter()
            .take(6)
            .map(|(id, srv)| (id.clone(), srv.clone()))
            .collect();
        let mut servers_list = div().flex().flex_col().gap(px(3.0)).child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(theme.text))
                .child(format!("Configured MCP Servers ({})", mcp.servers.len())),
        );
        for (id, srv) in servers_snapshot {
            let target = match srv.transport {
                McpTransport::Stdio => format!(
                    "stdio · {} {}",
                    srv.command.as_deref().unwrap_or(""),
                    srv.args.join(" ")
                ),
                McpTransport::Http => format!("http · {}", srv.url.as_deref().unwrap_or("")),
            };
            let toggle_id = id.clone();
            let del_id = id.clone();

            servers_list = servers_list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(4.0))
                    .bg(rgb(theme.bg))
                    .text_size(px(11.0))
                    .child(format!("{id} · {target}"))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(4.0))
                            .child(render_pill(
                                theme,
                                if srv.enabled { "Enabled" } else { "Disabled" },
                                srv.enabled,
                                cx,
                                move |this, _, cx| {
                                    let sid = toggle_id.clone();
                                    this.update_settings_state(cx, move |cfg, _, _| {
                                        if let Some(entry) = cfg.mcp.servers.get_mut(&sid) {
                                            entry.enabled = !entry.enabled;
                                        }
                                    });
                                },
                            ))
                            .child(render_pill(
                                theme,
                                "Delete",
                                false,
                                cx,
                                move |this, _, cx| {
                                    let sid = del_id.clone();
                                    this.update_settings_state(cx, move |cfg, _, _| {
                                        cfg.mcp.servers.remove(&sid);
                                    });
                                },
                            )),
                    ),
            );
        }

        let transport_fields = match state.mcp_transport {
            McpTransport::Stdio => div()
                .flex()
                .flex_row()
                .gap(px(6.0))
                .child(div().w(px(150.0)).child(self.setting_input(
                    SettingsField::McpCommand,
                    "Command",
                    &state.mcp_command,
                    "npx",
                    cx,
                )))
                .child(div().flex_1().child(self.setting_input(
                    SettingsField::McpArgs,
                    "Args (space separated)",
                    &state.mcp_args,
                    "-y @modelcontextprotocol/server-filesystem .",
                    cx,
                )))
                .into_any_element(),
            McpTransport::Http => div()
                .child(self.setting_input(
                    SettingsField::McpUrl,
                    "HTTP Endpoint URL",
                    &state.mcp_url,
                    "http://127.0.0.1:8080/mcp",
                    cx,
                ))
                .into_any_element(),
        };

        let add_server_box = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .p(px(8.0))
            .rounded(px(6.0))
            .bg(rgb(theme.bg))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_end()
                    .gap(px(6.0))
                    .child(div().w(px(150.0)).child(self.setting_input(
                        SettingsField::McpServerId,
                        "Server ID",
                        &state.mcp_server_id,
                        "filesystem",
                        cx,
                    )))
                    .child(render_pill(
                        theme,
                        "Stdio",
                        state.mcp_transport == McpTransport::Stdio,
                        cx,
                        |this, _, cx| {
                            this.update_settings_state(cx, |_, st, _| {
                                st.mcp_transport = McpTransport::Stdio;
                            });
                        },
                    ))
                    .child(render_pill(
                        theme,
                        "HTTP",
                        state.mcp_transport == McpTransport::Http,
                        cx,
                        |this, _, cx| {
                            this.update_settings_state(cx, |_, st, _| {
                                st.mcp_transport = McpTransport::Http;
                            });
                        },
                    ))
                    .child(div().flex_1().child(self.setting_input(
                        SettingsField::McpEnvKeys,
                        "Env Var Names (comma separated)",
                        &state.mcp_env_keys,
                        "GITHUB_TOKEN",
                        cx,
                    )))
                    .child(render_pill(
                        theme,
                        "+ Add MCP Server",
                        true,
                        cx,
                        |this, _, cx| {
                            this.update_settings_state(cx, |cfg, st, _| {
                                match add_mcp_server_from_draft(cfg, st) {
                                    Ok(msg) => st.status_note = Some(msg),
                                    Err(err) => st.status_note = Some(err),
                                }
                            });
                        },
                    )),
            )
            .child(transport_fields);

        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .text_size(px(12.0))
            .child(globals)
            .child(servers_list)
            .child(add_server_box)
    }
}
