use hf_domain::launch_options::ClaudePromptPolicy;

#[test]
fn prompt_policy_is_selected_without_the_gated_task_runtime() {
    let expected = if cfg!(target_os = "linux") {
        ClaudePromptPolicy::LinuxStdin
    } else {
        ClaudePromptPolicy::RecordedMac
    };
    assert_eq!(hf_host::prompt_policy::selected(), expected);
}
