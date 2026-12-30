// Auto-generated code, DO NOT EDIT DIRECTLY!
// To regenerate: `cargo lintgen`

pub(crate) mod browser_security {
    pub mod detect_mixed_content;
    pub mod no_allow_arbitrary_loads;
    pub mod no_angular_bypass_sanitization;
    pub mod no_clickjacking;
    pub mod no_client_side_auth_logic;
    pub mod no_cookie_auth_tokens;
    pub mod no_credentials_in_query_params;
    pub mod no_disabled_certificate_validation;
    pub mod no_document_cookie;
    pub mod no_dynamic_service_worker_url;
    pub mod no_eval;
    pub mod no_filereader_innerhtml;
    pub mod no_http_urls;
    pub mod no_incomplete_url_sanitization;
    pub mod no_ineffective_csp_directive;
    pub mod no_innerhtml;
    pub mod no_insecure_redirects;
    pub mod no_insecure_websocket;
    pub mod no_invalid_sri_integrity;
    pub mod no_javascript_url;
    pub mod no_jwt_in_storage;
    pub mod no_missing_cors_check;
    pub mod no_missing_csrf_protection;
    pub mod no_missing_security_headers;
    pub mod no_password_in_url;
    pub mod no_permissive_cors;
    pub mod no_postmessage_innerhtml;
    pub mod no_postmessage_wildcard_origin;
    pub mod no_sensitive_cookie_js;
    pub mod no_sensitive_data_in_analytics;
    pub mod no_sensitive_data_in_cache;
    pub mod no_sensitive_indexeddb;
    pub mod no_sensitive_localstorage;
    pub mod no_sensitive_sessionstorage;
    pub mod no_tracking_without_consent;
    pub mod no_unencrypted_transmission;
    pub mod no_unescaped_url_parameter;
    pub mod no_unsafe_dompurify_config;
    pub mod no_unsafe_eval_csp;
    pub mod no_unsafe_inline_csp;
    pub mod no_unvalidated_deeplinks;
    pub mod no_websocket_eval;
    pub mod no_websocket_innerhtml;
    pub mod no_worker_message_innerhtml;
    pub mod require_blob_url_revocation;
    pub mod require_cookie_secure_attrs;
    pub mod require_csp_headers;
    pub mod require_css_escape;
    pub mod require_https_only;
    pub mod require_mime_type_validation;
    pub mod require_postmessage_origin_check;
    pub mod require_subresource_integrity;
    pub mod require_url_validation;
    pub mod require_websocket_wss;
}
pub(crate) mod eslint {
    pub mod array_bracket_newline;
    pub mod array_bracket_spacing;
    pub mod array_element_newline;
    pub mod arrow_parens;
    pub mod arrow_spacing;
    pub mod block_spacing;
    pub mod brace_style;
    pub mod callback_return;
    pub mod camelcase;
    pub mod comma_dangle;
    pub mod comma_spacing;
    pub mod comma_style;
    pub mod computed_property_spacing;
    pub mod consistent_return;
    pub mod consistent_this;
    pub mod dot_location;
    pub mod dot_notation;
    pub mod eol_last;
    pub mod func_call_spacing;
    pub mod function_call_argument_newline;
    pub mod function_paren_newline;
    pub mod generator_star_spacing;
    pub mod global_require;
    pub mod handle_callback_err;
    pub mod id_blacklist;
    pub mod implicit_arrow_linebreak;
    pub mod indent;
    pub mod indent_legacy;
    pub mod jsx_quotes;
    pub mod key_spacing;
    pub mod keyword_spacing;
    pub mod line_comment_position;
    pub mod linebreak_style;
    pub mod lines_around_comment;
    pub mod lines_around_directive;
    pub mod lines_between_class_members;
    pub mod max_len;
    pub mod max_statements_per_line;
    pub mod multiline_comment_style;
    pub mod multiline_ternary;
    pub mod new_parens;
    pub mod newline_after_var;
    pub mod newline_before_return;
    pub mod newline_per_chained_call;
    pub mod no_buffer_constructor;
    pub mod no_catch_shadow;
    pub mod no_confusing_arrow;
    pub mod no_debugger;
    pub mod no_dupe_args;
    pub mod no_extra_parens;
    pub mod no_extra_semi;
    pub mod no_floating_decimal;
    pub mod no_invalid_this;
    pub mod no_mixed_operators;
    pub mod no_mixed_requires;
    pub mod no_mixed_spaces_and_tabs;
    pub mod no_multi_spaces;
    pub mod no_multiple_empty_lines;
    pub mod no_native_reassign;
    pub mod no_negated_in_lhs;
    pub mod no_new_object;
    pub mod no_new_require;
    pub mod no_new_symbol;
    pub mod no_octal;
    pub mod no_octal_escape;
    pub mod no_path_concat;
    pub mod no_process_env;
    pub mod no_process_exit;
    pub mod no_restricted_modules;
    pub mod no_restricted_syntax;
    pub mod no_return_await;
    pub mod no_spaced_func;
    pub mod no_sync;
    pub mod no_tabs;
    pub mod no_trailing_spaces;
    pub mod no_undef_init;
    pub mod no_whitespace_before_property;
    pub mod nonblock_statement_body_position;
    pub mod object_curly_newline;
    pub mod object_curly_spacing;
    pub mod object_property_newline;
    pub mod one_var_declaration_per_line;
    pub mod operator_linebreak;
    pub mod padded_blocks;
    pub mod padding_line_between_statements;
    pub mod prefer_reflect;
    pub mod quote_props;
    pub mod quotes;
    pub mod require_atomic_updates;
    pub mod rest_spread_spacing;
    pub mod semi;
    pub mod semi_spacing;
    pub mod semi_style;
    pub mod space_before_blocks;
    pub mod space_before_function_paren;
    pub mod space_in_parens;
    pub mod space_infix_ops;
    pub mod space_unary_ops;
    pub mod spaced_comment;
    pub mod strict;
    pub mod switch_colon_spacing;
    pub mod template_curly_spacing;
    pub mod template_tag_spacing;
    pub mod wrap_iife;
    pub mod wrap_regex;
    pub mod yield_star_spacing;
}
pub(crate) mod eslint_react {
    pub mod dom_no_dangerously_set_innerhtml;
    pub mod dom_no_dangerously_set_innerhtml_with_children;
    pub mod dom_no_find_dom_node;
    pub mod dom_no_flush_sync;
    pub mod dom_no_hydrate;
    pub mod dom_no_missing_button_type;
    pub mod dom_no_missing_iframe_sandbox;
    pub mod dom_no_render;
    pub mod dom_no_render_return_value;
    pub mod dom_no_script_url;
    pub mod dom_no_string_style_prop;
    pub mod dom_no_unknown_property;
    pub mod dom_no_unsafe_iframe_sandbox;
    pub mod dom_no_unsafe_target_blank;
    pub mod dom_no_use_form_state;
    pub mod dom_no_void_elements_with_children;
    pub mod jsx_no_children_prop;
    pub mod jsx_no_children_prop_with_children;
    pub mod jsx_no_comment_textnodes;
    pub mod jsx_no_key_after_spread;
    pub mod jsx_no_leaked_dollar;
    pub mod jsx_no_leaked_semicolon;
    pub mod jsx_no_namespace;
    pub mod jsx_no_useless_fragment;
    pub mod naming_convention_context_name;
    pub mod naming_convention_id_name;
    pub mod naming_convention_ref_name;
    pub mod no_access_state_in_setstate;
    pub mod no_array_index_key;
    pub mod no_children_count;
    pub mod no_children_for_each;
    pub mod no_children_map;
    pub mod no_children_only;
    pub mod no_children_to_array;
    pub mod no_class_component;
    pub mod no_clone_element;
    pub mod no_component_will_mount;
    pub mod no_component_will_receive_props;
    pub mod no_component_will_update;
    pub mod no_context_provider;
    pub mod no_create_ref;
    pub mod no_direct_mutation_state;
    pub mod no_duplicate_key;
    pub mod no_forward_ref;
    pub mod no_missing_component_display_name;
    pub mod no_missing_context_display_name;
    pub mod no_missing_key;
    pub mod no_misused_capture_owner_stack;
    pub mod no_nested_component_definitions;
    pub mod no_nested_lazy_component_declarations;
    pub mod no_set_state_in_component_did_mount;
    pub mod no_set_state_in_component_did_update;
    pub mod no_set_state_in_component_will_update;
    pub mod no_unnecessary_use_prefix;
    pub mod no_unsafe_component_will_mount;
    pub mod no_unsafe_component_will_receive_props;
    pub mod no_unsafe_component_will_update;
    pub mod no_unstable_context_value;
    pub mod no_unstable_default_props;
    pub mod no_unused_class_component_members;
    pub mod no_unused_state;
    pub mod no_use_context;
    pub mod rsc_function_definition;
    pub mod web_api_no_leaked_event_listener;
    pub mod web_api_no_leaked_fetch;
    pub mod web_api_no_leaked_intersection_observer;
    pub mod web_api_no_leaked_interval;
    pub mod web_api_no_leaked_resize_observer;
    pub mod web_api_no_leaked_timeout;
}
pub(crate) mod expo {
    pub mod no_dynamic_env_var;
    pub mod no_env_var_destructuring;
    pub mod prefer_box_shadow;
    pub mod use_dom_exports;
}
pub(crate) mod import {
    pub mod dynamic_import_chunkname;
}
pub(crate) mod import_x {
    pub mod dynamic_import_chunkname;
}
pub(crate) mod jsx_a11y {
    pub mod accessible_emoji;
    pub mod label_has_for;
    pub mod no_onchange;
}
pub(crate) mod laststance_react_next {
    pub mod all_memo;
    pub mod jsx_no_useless_fragment;
    pub mod no_context_provider;
    pub mod no_deopt_use_callback;
    pub mod no_deopt_use_memo;
    pub mod no_direct_use_effect;
    pub mod no_duplicate_key;
    pub mod no_forward_ref;
    pub mod no_jsx_iife;
    pub mod no_jsx_without_return;
    pub mod no_missing_button_type;
    pub mod no_missing_component_display_name;
    pub mod no_missing_key;
    pub mod no_nested_component_definitions;
    pub mod no_prop_drilling;
    pub mod no_react_context;
    pub mod no_set_state_prop_drilling;
    pub mod no_use_reducer;
    pub mod prefer_stable_context_value;
    pub mod prefer_usecallback_for_memoized_component;
    pub mod prefer_usecallback_might_work;
    pub mod prefer_usememo_for_memoized_component;
    pub mod prefer_usememo_might_work;
}
pub(crate) mod nextjs {
    pub mod no_location_assign_relative_destination;
}
pub(crate) mod react {
    pub mod exhaustive_deps;
    pub mod rules_of_hooks;
}
pub(crate) mod react_you_might_not_need_an_effect {
    pub mod no_adjust_state_on_prop_change;
    pub mod no_chain_state_updates;
    pub mod no_derived_state;
    pub mod no_event_handler;
    pub mod no_external_store_subscription;
    pub mod no_initialize_state;
    pub mod no_pass_data_to_parent;
    pub mod no_pass_live_state_to_parent;
    pub mod no_reset_all_state_on_prop_change;
}
pub(crate) mod sort_keys_custom_order {
    pub mod export_object_keys;
    pub mod import_object_keys;
    pub mod object_keys;
    pub mod type_keys;
}
pub(crate) mod sort_keys_fix {
    #[expect(clippy::module_inception, reason = "the plugin has a rule of its own name")]
    pub mod sort_keys_fix;
}
pub(crate) mod storybook {
    pub mod await_interactions;
    pub mod context_in_play_function;
    pub mod csf_component;
    pub mod default_exports;
    pub mod hierarchy_separator;
    pub mod meta_satisfies_type;
    pub mod no_redundant_story_name;
    pub mod no_renderer_packages;
    pub mod no_stories_of;
    pub mod no_title_property_in_meta;
    pub mod no_uninstalled_addons;
    pub mod prefer_pascal_case;
    pub mod static_csf_properties;
    pub mod story_exports;
    pub mod use_storybook_expect;
    pub mod use_storybook_testing_library;
}
