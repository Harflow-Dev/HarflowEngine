//! The fresh-process cases of the cancellation owner runner, and a guard that the registry and the
//! ignored test functions of this directory agree. The runner (`cancel_subprocess`) runs each case
//! alone in a new test process because every task root leases a lock file for the life of its process.
use std::{collections::BTreeSet, fs, path::Path};

const RUNNER_REASONS: [&str; 2] = [
    "run in a fresh process by the cancellation owner test runner",
    "run in a fresh process by the cancellation subprocess runner",
];
const HELPER_REASON: &str = "output capture fixture for cancellation subprocess runner";
const HELPERS: [&str; 3] = [
    "cancel_subprocess::large_output_helper",
    "cancel_subprocess::inherited_descriptor_helper",
    "cancel_subprocess::descriptor_holder_helper",
];
const PREFIX: &str = "task_runtime::tests::";

pub(super) const CASES: &[&str] = &[
    "task_runtime::tests::codex_process_cases::claude_dispatch_inventories_a_finished_codex_run",
    "task_runtime::tests::codex_process_cases::internal_dispatch_preflights_before_t0",
    "task_runtime::tests::codex_process_cases::codex_starts_and_settles",
    "task_runtime::tests::codex_process_cases::unsupported_codex_is_definitely_not_started",
    "task_runtime::tests::codex_process_cases::codex_cancels_with_term_and_kill",
    "task_runtime::tests::codex_writer_cases::session_publication_survives_omissions_and_cancel",
    "task_runtime::tests::codex_writer_cases::capture_edge_cases_settle_without_quota_evidence",
    "task_runtime::tests::codex_writer_cases::quota_sources_settle_and_disclose",
    "task_runtime::tests::dispatch_environment::codex_probe_and_child_receive_only_the_reduced_environment",
    "task_runtime::tests::writer_permission_cases::pinned_permission_replay_preserves_result_and_events",
    "task_runtime::tests::writer_permission_boundary_cases::permission_requires_a_closed_turn_and_outstanding_root_tool",
    "task_runtime::tests::writer_permission_boundary_cases::permission_frame_cannot_complete_a_tool_or_supply_denial_authority",
    "task_runtime::tests::writer_denial_cases::strict_result_scope_and_array_limit",
    "task_runtime::tests::writer_denial_cases::pinned_result_discloses_only_bounded_identity",
    "task_runtime::tests::writer_denial_cases::denial_without_summary_and_late_gap",
    "task_runtime::tests::writer_denial_cases::loss_quota_cancel_and_full_recording_do_not_disclose",
    "task_runtime::tests::writer_eof_result_cases::adopted_cancel_refuses_unterminated_success",
    "task_runtime::tests::writer_eof_result_cases::eof_store_refusal_poisons_writer_without_fallback_or_ack",
    "task_runtime::tests::writer_eof_result_cases::nested_usage_truncation_keeps_clean_eof_result",
    "task_runtime::tests::writer_eof_result_cases::pinned_success_and_recorded_r01_publish_at_eof",
    "task_runtime::tests::writer_eof_result_cases::stderr_quota_and_unadopted_cancel_at_result_eof",
    "task_runtime::tests::writer_signed_thinking_cases::pinned_signed_snapshot_preserves_result_and_event_projection",
    "task_runtime::tests::writer_signed_thinking_cases::signed_snapshot_requires_one_open_block_and_matching_session",
    "task_runtime::tests::writer_signed_thinking_cases::signed_snapshot_after_result_keeps_witness_without_summary_or_events",
    "task_runtime::tests::writer_signed_thinking_cases::signed_snapshot_preserves_turn_and_background_refuses_it",
    "task_runtime::tests::writer_thinking_cases::pinned_thinking_replay_preserves_result_and_event_projection",
    "task_runtime::tests::writer_thinking_cases::invalid_thinking_before_result_marks_gap_and_refuses_later_result",
    "task_runtime::tests::writer_thinking_cases::late_thinking_keeps_original_witness_but_disqualifies_summary",
    "task_runtime::tests::writer_error_cases::pinned_positive_error_envelopes_fail_without_gaps_and_keep_the_result_witness",
    "task_runtime::tests::writer_error_cases::quota_error_without_result_closes_input_then_settles_failed",
    "task_runtime::tests::writer_error_cases::negative_error_envelopes_keep_strict_gap_and_prior_result_behavior",
    "task_runtime::tests::writer_quota_capture_cases::stream_error_private_fact_binds_original_line",
    "task_runtime::tests::writer_quota_capture_cases::private_quota_fact_follows_committed_capture_across_both_pipes",
    "task_runtime::tests::writer_quota_capture_cases::private_quota_fact_survives_gap_and_adopted_cancel_without_public_disclosure",
    "task_runtime::tests::writer_quota_capture_cases::unterminated_and_unsupported_quota_lines_leave_no_private_fact",
    "task_runtime::tests::writer_turn_cap_cases::admitted_root_turn_cap_times_out_for_exit_shapes_and_both_error_flags",
    "task_runtime::tests::writer_turn_cap_cases::nested_cap_is_not_a_root_turn_cap_and_capture_gap_suppresses_classification",
    "task_runtime::tests::writer_turn_cap_cases::acknowledged_quota_diagnostic_precedes_turn_cap_on_both_pipes",
    "task_runtime::tests::writer_turn_cap_cases::turn_cap_requires_a_terminated_line_and_the_exact_subtype",
    "task_runtime::tests::writer_turn_cap_cases::turn_cap_does_not_disclose_permission_denials_or_summary",
    "task_runtime::tests::writer_turn_cap_cases::adopted_cancel_remains_the_terminal_outcome_after_turn_cap",
    "task_runtime::tests::writer_quota_cases::stdout_rate_limit_after_result_preserves_first_integer_reset",
    "task_runtime::tests::writer_quota_cases::stdout_rate_limit_preserves_float_reset_and_omits_invalid_reset",
    "task_runtime::tests::writer_quota_cases::stdout_rate_limit_latches_first_and_nested_metadata_has_no_authority",
    "task_runtime::tests::writer_quota_cases::stdout_rate_limit_is_disqualified_by_later_capture_gap",
    "task_runtime::tests::writer_quota_cases::first_diagnostic_wins_across_acknowledged_output_pipes",
    "task_runtime::tests::writer_quota_cases::foreign_stdout_rate_limit_does_not_set_quota_status",
    "task_runtime::tests::writer_metadata_cases::pinned_metadata_replay_preserves_result_and_summary",
    "task_runtime::tests::writer_metadata_cases::strict_metadata_refusals_keep_the_first_result",
    "task_runtime::tests::writer_metadata_quota_cases::quota_orders_and_legacy_gaps_preserve_classification",
    "task_runtime::tests::writer_metadata_quota_cases::pre_result_summaries_without_valid_root_are_refused",
    "task_runtime::tests::writer_metadata_quota_cases::late_assistant_activity_after_summary_marks_a_gap",
    "task_runtime::tests::writer_metadata_quota_cases::post_result_allowed_rate_metadata_refuses_nonroot_and_effects",
    "task_runtime::tests::writer_quota_cases::stdout_quota_publication_failure_does_not_promote_shared_diagnostic",
    "task_runtime::tests::writer_quota_cases::stdout_diagnostic_wins_over_unterminated_stderr_tail",
    "task_runtime::tests::writer_stderr_cases::quota_stderr_overrides_successful_result_only_after_clean_capture",
    "task_runtime::tests::writer_stderr_cases::unsupported_or_oversized_stderr_keeps_legacy_completion",
    "task_runtime::tests::writer_stderr_cases::loss_first_attested_at_finish_keeps_legacy_completion",
    "task_runtime::tests::writer_stderr_cases::adopted_cancel_precedes_stderr_quota_diagnostic",
    "task_runtime::tests::cancel_owner_cases::empty_cancel_poll_keeps_the_cached_envelope_valid_for_later_capture_and_finish",
    "task_runtime::tests::cancel_owner_cases::adopted_request_signals_the_original_child_once_and_finishes_cancelled",
    "task_runtime::tests::cancel_owner_cases::kill_escalation_uses_five_second_boundary_and_occurs_once",
    "task_runtime::tests::cancel_owner_cases::identity_mismatch_refusals_keep_owner_custody_until_child_exit",
    "task_runtime::tests::cancel_owner_failure_cases::failure_after_term_retains_child_and_prevents_kill_escalation",
    "task_runtime::tests::cancel_owner_failure_cases::illegal_adoption_ack_retains_without_advancing_the_owner_cache",
    "task_runtime::tests::cancel_owner_failure_cases::mismatched_adoption_envelope_retains_without_advancing_the_owner_cache",
    "task_runtime::tests::cancel_owner_failure_cases::corrupt_pending_request_read_retains_without_cancelling",
    "task_runtime::tests::cancel_owner_failure_cases::failed_atomic_adoption_retains_without_publishing_cancel",
    "task_runtime::tests::owner_cases::adoption_then_natural_exit_before_signal_is_cancelled_without_signal",
    "task_runtime::tests::owner_cases::request_after_owner_observed_exit_loses_and_remains_unadopted",
    "task_runtime::tests::writer_cases::empty_cancel_polls_leave_writer_healthy_then_adoption_preserves_result_summary",
    "task_runtime::tests::writer_blank_eof_cases::blank_stdout_eof_preserves_result_and_exact_capture_endpoint",
    "task_runtime::tests::writer_blank_eof_cases::python_whitespace_and_fragmented_unicode_whitespace_are_accepted",
    "task_runtime::tests::writer_blank_eof_cases::blank_tails_preserve_each_quota_source",
    "task_runtime::tests::writer_blank_eof_cases::blank_tail_preserves_stderr_quota_source",
    "task_runtime::tests::writer_blank_eof_cases::unqualified_blank_tails_preserve_legacy_gap_and_loss_behavior",
    "task_runtime::tests::writer_blank_eof_cases::adopted_cancel_and_mismatched_proof_refuse_blank_tail_finalization",
    "task_runtime::tests::writer_blank_eof_cases::mismatched_stderr_proof_refuses_blank_tail_finalization",
    "task_runtime::tests::control_busy::control_write_retries_busy_before_open_and_request_with_one_deadline",
    "task_runtime::tests::writer_owner_loss::clean_owner_eof_after_ack_closes_descriptors_before_hold",
    "task_runtime::tests::writer_owner_loss::prepared_writer_exits_cleanly_on_eof_without_creating_a_task",
    "task_runtime::tests::writer_owner_loss::owner_loss_before_parent_validation_retains_the_buffered_command",
    "task_runtime::tests::writer_owner_loss::owner_loss_during_ack_send_retains_without_an_acknowledgement",
    "task_runtime::tests::writer_owner_loss::partial_frame_eof_retains_the_poisoned_writer",
    "task_runtime::tests::writer_owner_loss::poisoned_writer_does_not_use_the_clean_eof_boundary",
    "task_runtime::tests::writer_cases::append_uncertainty_never_becomes_terminal_fact",
    "task_runtime::tests::writer_owner_loss::unpublished_raw_bytes_refuse_the_clean_eof_boundary_without_prior_poison",
    "task_runtime::tests::survivor_cancel_cases::discovery_precedes_term_and_the_publication_follows_it",
    "task_runtime::tests::survivor_cancel_cases::skipped_publication_does_not_delay_term_or_kill",
    "task_runtime::tests::survivor_cancel_cases::fatal_publication_after_term_keeps_custody_and_sends_no_kill",
    "task_runtime::tests::survivor_cancel_cases::adoption_followed_by_natural_exit_discovers_nothing",
    "task_runtime::tests::survivor_cancel_cases::exit_during_the_signal_stops_discovery_for_good",
    "task_runtime::tests::survivor_control_cases::cancel_reporting_read_is_guarded_and_never_fails_the_committed_cancel",
    "task_runtime::tests::survivor_marker_cases::an_unrecordable_marker_still_flushes_the_pending_archive_before_the_terminal",
    "task_runtime::tests::survivor_marker_cases::a_fatal_marker_acknowledgement_retains_the_owner_and_publishes_no_terminal",
    "task_runtime::tests::survivor_cancel_cases::cancel_time_discovery_defers_the_periodic_scan",
    "task_runtime::tests::survivor_owner_cases::marker_is_recorded_once_between_the_last_discovery_and_the_terminal_publication",
    "task_runtime::tests::survivor_owner_cases::zero_item_archive_is_created_for_the_marker_when_nothing_was_discovered",
    "task_runtime::tests::survivor_owner_cases::skipped_marker_acknowledgement_never_blocks_the_terminal",
    "task_runtime::tests::survivor_owner_cases::a_pending_archive_is_flushed_by_the_marker_exchange",
    "task_runtime::tests::survivor_marker_cases::an_unrecordable_marker_is_skipped_locally_and_nothing_is_sent",
    "task_runtime::tests::survivor_owner_cases::an_exit_seen_before_the_first_scan_never_discovers",
    "task_runtime::tests::survivor_owner_cases::running_task_with_a_marker_reads_and_cancels_validly_then_completes",
    "task_runtime::tests::survivor_owner_cases::running_task_with_a_marker_stays_valid_when_the_terminal_publication_fails",
    "task_runtime::tests::survivor_pipe_cases::pipe_holding_descendant_is_reported_running_then_terminates_with_the_marker",
    "task_runtime::tests::survivor_pipe_cases::skipped_final_write_with_a_recorded_live_descendant_reports_it_present_but_unrecorded",
    "task_runtime::tests::owner_idle_cases::original_owner_closes_idle_child_and_keeps_final_result_conservative",
    "task_runtime::tests::owner_idle_cases::explicit_incidental_policy_uses_the_same_conservative_cutoff",
    "task_runtime::tests::owner_idle_cases::no_background_closes_naturally_without_waiting_for_idle_timeout",
    "task_runtime::tests::owner_idle_cases::a_natural_followup_turn_restarts_the_idle_interval",
    "task_runtime::tests::owner_idle_cases::partial_background_frame_keeps_owner_input_open_past_the_idle_limit",
    "task_runtime::tests::owner_idle_cases::pending_cancel_prevents_idle_cutoff_and_remains_the_terminal_outcome",
    "task_runtime::tests::owner_idle_cases::fixture_idle_codec_rejects_mismatched_policy_and_production_v2_bytes",
    "task_runtime::tests::owner_idle_selective_stop_cases::declared_incidental_run_uses_writer_stop_once_and_keeps_original_success",
    "task_runtime::tests::owner_idle_selective_stop_cases::owner_idle_selective_stop_writes_once_and_preserves_only_the_measured_order",
    "task_runtime::tests::owner_idle_selective_stop_cases::pending_cancel_after_child_exit_forces_conservative_terminal_fallback",
    "task_runtime::tests::owner_idle_race_cases::late_complete_frames_invalidate_the_confirmed_idle_permit",
    "task_runtime::tests::owner_eof_replay::declared_incidental_natural_background_completion_publishes_success",
    "task_runtime::tests::owner_eof_replay::owner_reopens_and_drains_background_followup_after_idle_stdin_close",
    "task_runtime::tests::ack_loss::ack_loss_after_t0_requires_positive_no_spawn_proof",
    "task_runtime::tests::ack_loss::ack_loss_after_t1_reports_unknown_and_never_relaunches",
    "task_runtime::tests::ack_loss::unsupported_version_is_a_positive_refusal",
    "task_runtime::tests::ack_loss::ack_loss_after_t2_reports_unknown_and_owner_retains_custody",
    "task_runtime::tests::ack_loss::ack_loss_around_started_send_effects_once",
    "task_runtime::tests::caller_policy::run_refuses_detected_agent_ancestry",
    "task_runtime::tests::caller_policy::run_refuses_unreadable_caller_inventory",
    "task_runtime::tests::caller_policy::claude_dispatch_accepts_a_root_with_an_unrelated_codex_intent",
    "task_runtime::tests::caller_policy::run_refuses_incomplete_ancestry",
    "task_runtime::tests::caller_policy::run_refuses_caller_change_at_final_observation",
    "task_runtime::tests::caller_policy::ordinary_shell_parent_is_not_agent_evidence",
    "task_runtime::tests::workflow_authority::save_and_delete_refuse_a_caller_descended_from_a_recorded_task",
    "task_runtime::tests::workflow_authority::an_ordinary_shell_caller_may_save_and_delete",
    "task_runtime::tests::workflow_authority::an_unconfirmed_caller_chain_refuses_without_creating_the_root",
    "task_runtime::tests::workflow_authority::an_unreadable_caller_record_refuses_without_creating_the_root",
    "task_runtime::tests::workflow_authority::a_caller_that_changes_before_the_root_is_created_creates_nothing",
    "task_runtime::tests::workflow_authority::a_caller_that_changes_at_each_checkpoint_leaves_the_catalog_unchanged",
    "task_runtime::tests::workflow_authority::a_caller_that_changes_under_the_init_lease_creates_nothing_even_when_later_checks_pass",
    "task_runtime::tests::workflow_authority::an_entropy_failure_refuses_a_save_and_changes_nothing",
    "task_runtime::tests::caller_policy::run_refuses_caller_change_under_the_init_lease",
    "task_runtime::tests::startup_owner::delays_at_every_stage_add_up_against_one_production_budget",
    "task_runtime::tests::startup_owner::owner_entry_fails_when_the_invitation_outlasts_the_startup_budget",
    "task_runtime::tests::startup_owner::run_owner_returns_one_when_its_entry_fails",
    "task_runtime::tests::startup_owner::environment_reception_fails_at_the_startup_deadline",
    "task_runtime::tests::startup_owner::the_ready_wait_fails_at_the_startup_deadline_not_a_fresh_window",
    "task_runtime::tests::startup_owner::the_intent_acknowledgement_fails_at_the_startup_deadline",
    "task_runtime::tests::startup_owner::prepare_claude_fails_when_the_budget_ran_out_before_it",
    "task_runtime::tests::startup_owner::the_spawn_acknowledgement_fails_at_the_startup_deadline",
    "task_runtime::tests::startup_owner::initial_input_fails_when_the_budget_ran_out_after_publication",
    "task_runtime::tests::startup_environment::startup_ends_the_wait_for_a_first_frame_that_never_comes_in_time",
    "task_runtime::tests::startup_environment::startup_ends_a_stalled_transfer_before_the_overall_deadline",
    "task_runtime::tests::startup_environment::the_overall_deadline_ends_a_stalled_transfer_before_startup",
    "task_runtime::tests::startup_environment::a_transfer_inside_both_bounds_completes_after_the_overall_start",
    "task_runtime::tests::startup_launch::the_post_t0_budget_is_consulted_once_after_t0_and_bounds_the_launch",
    "task_runtime::tests::startup_launch::a_failure_at_t0_never_reaches_the_post_t0_budget",
    "task_runtime::tests::startup_launch::the_two_budgets_are_independent_and_default_when_no_hook_answers",
    "task_runtime::tests::startup_launch::a_launch_whose_owner_never_answers_ends_at_its_one_deadline_as_unknown",
    "task_runtime::tests::startup_cancel::before_publication_cancel_targets_nothing_and_resume_refuses",
    "task_runtime::tests::startup_cancel::after_a_normal_start_cancel_is_recorded_and_adopted",
    "task_runtime::tests::startup_refusal::a_refusal_under_a_slow_writer_inside_the_budget_is_a_definite_not_started",
    "task_runtime::tests::startup_refusal::a_not_started_commit_past_the_startup_deadline_is_not_a_definite_refusal",
    "task_runtime::tests::startup_refusal::a_writer_that_settles_inside_the_budget_keeps_the_refusal_definite",
    "task_runtime::tests::startup_refusal::a_writer_that_does_not_settle_by_the_deadline_turns_the_refusal_into_retention",
    "task_runtime::tests::startup_writer::a_late_intent_and_a_late_spawn_are_served_inside_the_production_budget",
    "task_runtime::tests::startup_writer::a_missing_intent_fails_the_writer_at_its_startup_deadline",
    "task_runtime::tests::startup_writer::startup_expired_before_raw_preparation_fails_the_writer_before_any_task",
    "task_runtime::tests::startup_writer::a_spawn_published_after_the_startup_deadline_is_not_committed_or_acknowledged",
    "task_runtime::tests::startup_writer::a_not_started_inside_the_budget_is_committed_and_replied",
    "task_runtime::tests::startup_writer::claude_writer_refuses_probe_stderr",
    "task_runtime::tests::startup_writer::a_not_started_committed_after_the_startup_deadline_gets_no_reply",
    "task_runtime::tests::startup_cancel::after_retention_cancel_is_recorded_but_never_adopted",
    "task_runtime::tests::burst_cases::unbuffered_burst_completes_without_loss",
    "task_runtime::tests::burst_cases::megabyte_burst_with_slowed_writer_loses_nothing",
    "task_runtime::tests::burst_cases::spawn_window_cross_block_reaches_known_loss_and_settles",
    "task_runtime::tests::burst_cases::child_that_never_reads_input_keeps_unknown_retention",
    "task_runtime::tests::busy_io_run::a_run_whose_io_lock_is_held_briefly_before_t0_waits_and_starts_its_task",
    "task_runtime::tests::busy_io_run::a_run_whose_io_lock_outlasts_the_cutoff_is_state_busy_and_never_records_a_late_t0",
    "task_runtime::tests::empty_root_run::run_on_an_empty_or_own_lock_only_root_reaches_the_launch",
    "task_runtime::tests::empty_root_run::run_on_a_stray_root_is_refused_before_any_t0_probe_or_spawn",
    "task_runtime::tests::empty_root_run::run_that_reaches_the_cutoff_before_t0_is_state_busy_and_records_nothing",
    "task_runtime::tests::io_lock_opens::t0_waits_for_a_busy_io_lock_only_until_its_cutoff_and_records_nothing_before_it_succeeds",
    "task_runtime::tests::io_lock_opens::the_owner_validation_and_task_writer_opens_wait_out_a_briefly_held_io_lock",
    "task_runtime::tests::launch_cases::a_positional_run_starts_with_the_prompt_in_argv_and_stdin_on_dev_null",
    "task_runtime::tests::launch_cases::a_live_run_without_stdout_still_closes_the_initial_event_stream",
    "task_runtime::tests::launch_cases::a_piped_once_run_delivers_exactly_the_prompt_and_then_end_of_file",
    "task_runtime::tests::linux_prompt_cases::an_injected_linux_policy_pipes_a_small_capped_prompt_to_the_fake_child_and_closes_stdin",
    "task_runtime::tests::launch_cases::a_live_run_of_a_restricted_freedom_keeps_its_pipe_and_discloses_its_freedom",
    "task_runtime::tests::launch_cases::the_capped_shapes_report_no_live_input_channel",
    "task_runtime::tests::launch_cases::an_immediately_exiting_capped_child_is_not_refused",
    "task_runtime::tests::launch_cases::a_reader_that_closes_stdin_before_reading_settles_with_a_short_delivery",
    "task_runtime::tests::launch_cases::a_reader_that_leaves_mid_write_settles_with_input_bytes_below_the_prompt_length",
    "task_runtime::tests::launch_cases::an_agent_that_never_reads_poisons_the_write_at_the_deadline",
    "task_runtime::tests::launch_cases::a_writer_that_dies_between_t2_and_started_still_refuses_in_every_shape",
    "task_runtime::tests::launch_refusals::an_invocation_digest_bound_to_other_arguments_is_refused",
    "task_runtime::tests::launch_refusals::the_first_checkpoints_fixed_invocation_digest_does_not_bind_a_declared_launch",
    "task_runtime::tests::launch_refusals::a_declared_stdin_shape_that_the_prompt_does_not_produce_is_refused",
    "task_runtime::tests::launch_refusals::enforcement_that_differs_from_the_backends_disclosure_is_refused",
    "task_runtime::tests::launch_refusals::a_prompt_that_differs_from_the_bound_bytes_is_refused_by_the_owner",
    "task_runtime::tests::launch_refusals::owner_policy_mismatches_and_historical_legacy_are_refused_before_writer_or_probe",
    "task_runtime::tests::launch_refusals::t0_refuses_what_it_can_see_before_any_owner_exists",
    "task_runtime::tests::open_stage::a_changed_caller_is_refused_before_an_empty_root_is_initialized",
    "task_runtime::tests::open_stage::open_stage_cases",
    "task_runtime::tests::open_wait::a_root_already_partly_written_when_the_run_first_looks_is_waited_for",
    "task_runtime::tests::open_race::open_race_cases",
    "task_runtime::tests::owner_cases::short_completion_before_started_returns_same_task_id_and_terminal_state",
    "task_runtime::tests::owner_cases::writer_loss_poisons_mutation_and_keeps_storage_free_drain",
    "task_runtime::tests::owner_cases::reader_saturation_is_bounded_and_reported_incomplete",
    "task_runtime::tests::owner_process_cases::held_descendant_pipe_does_not_fake_eof_or_completion",
    "task_runtime::tests::owner_process_cases::task_never_records_acceptance_recorded_or_cancelled",
    "task_runtime::tests::owner_process_cases::agent_exit_before_stdin_read_is_unknown_and_retained",
    "task_runtime::tests::owner_process_cases::owner_level_malformed_output_reaches_a_terminal_after_stdin_closes",
    "task_runtime::tests::startup_link_cases::attachment_fault_records_writer_attach",
    "task_runtime::tests::startup_link_cases::later_ready_fault_records_writer_ready",
    "task_runtime::tests::startup_link_cases::nonstartup_cause_uses_v1_even_with_a_step",
    "task_runtime::tests::startup_retained_cases::ready_wait_after_claim_commit_records_writer_ready",
    "task_runtime::tests::startup_retained_cases::raw_ready_wait_records_raw_ready",
    "task_runtime::tests::startup_retained_cases::spawn_exchange_before_commit_records_publication",
    "task_runtime::tests::startup_retained_cases::spawn_exchange_after_commit_records_publication",
    "task_runtime::tests::retained_cause_cases::post_t1_failure_records_retained_cause",
    "task_runtime::tests::retained_cause_cases::writer_start_refusal_records_writer_source_tag",
    "task_runtime::tests::retained_cause_cases::cause_skipped_when_root_still_group_accessible",
    "task_runtime::tests::retained_cause_cases::cause_partial_write_lacks_terminator",
    "task_runtime::tests::retained_cause_cases::cause_write_failure_still_retains",
    "task_runtime::tests::retained_cause_cases::cause_written_once_per_owner",
    #[cfg(debug_assertions)]
    "task_runtime::tests::retained_cause_cases::a_second_attempt_trips_the_debug_assertion",
    "task_runtime::tests::retained_cause_cases::pre_writer_retention_creates_no_payload_tree_and_no_cause_file",
    "task_runtime::tests::root_checks::run_refuses_group_accessible_existing_root_before_any_change",
    "task_runtime::tests::root_checks::root_mode_change_between_checks_refuses_before_intent",
    "task_runtime::tests::root_checks::a_root_created_by_run_is_owner_only",
    "task_runtime::tests::root_checks::run_refuses_a_symlinked_root_with_the_canonical_path_message",
    "task_runtime::tests::writer_cases::malformed_agent_output_marks_failed_and_keeps_draining",
    "task_runtime::tests::writer_cases::malformed_result_record_publishes_no_result",
    "task_runtime::tests::writer_cases::malformed_after_result_is_batch_independent",
    "task_runtime::tests::writer_terminal_cases::saturation_after_durable_result_completes_with_known_loss",
    "task_runtime::tests::writer_terminal_cases::finish_command_to_terminal_ack_for_stall_and_disconnect",
    "task_runtime::tests::writer_terminal_cases::known_loss_recording_failure_retains_without_terminal",
    "task_runtime::tests::writer_terminal_cases::zero_exit_without_matched_result_is_failed",
    "task_runtime::tests::writer_terminal_cases::idle_poisoning_error_retains_writer_without_ack",
];

/// `file::function` of every test in this directory carrying the one-line `#[ignore = "..."]`
/// attribute, grouped by reason class (runner reasons, output capture helpers). A trimmed line
/// that starts with `#[ignore` but is not that exact one-line form (bare or multi-line) panics.
fn ignored_functions() -> (BTreeSet<String>, BTreeSet<String>) {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/task_runtime/tests");
    let (mut runner, mut helpers) = (BTreeSet::new(), BTreeSet::new());
    for entry in fs::read_dir(&directory).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("rs") {
            continue;
        }
        let file = path.file_stem().unwrap().to_str().unwrap().to_string();
        let text = fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().map(str::trim).collect();
        for (at, line) in lines.iter().enumerate() {
            let Some(reason) = line
                .strip_prefix("#[ignore = \"")
                .and_then(|rest| rest.strip_suffix("\"]"))
            else {
                assert!(
                    !line.starts_with("#[ignore"),
                    "{file}:{}: an ignore attribute that is not the one-line form: {line}",
                    at + 1
                );
                continue;
            };
            let attributes = lines[at + 1..]
                .iter()
                .take_while(|next| next.starts_with("#["));
            // A case compiled only with debug assertions is registered only in such builds.
            if !cfg!(debug_assertions)
                && attributes.clone().any(|a| *a == "#[cfg(debug_assertions)]")
            {
                continue;
            }
            let declaration = lines[at + 1..]
                .iter()
                .find(|next| !next.starts_with("#["))
                .and_then(|next| next.strip_prefix("fn "))
                .unwrap_or_else(|| {
                    panic!("{file}: no function after the ignore at line {}", at + 1)
                });
            let name = format!("{file}::{}", declaration.split('(').next().unwrap());
            if RUNNER_REASONS.contains(&reason) {
                runner.insert(name);
            } else if reason == HELPER_REASON {
                helpers.insert(name);
            } else {
                panic!("{name}: an ignore reason the runner does not know: {reason}");
            }
        }
    }
    (runner, helpers)
}

#[test]
fn every_ignored_runner_case_is_registered_and_every_registration_exists() {
    let registered: Vec<&str> = CASES
        .iter()
        .map(|case| {
            case.strip_prefix(PREFIX)
                .unwrap_or_else(|| panic!("{case}"))
        })
        .collect();
    let unique: BTreeSet<String> = registered.iter().map(|case| (*case).to_string()).collect();
    assert_eq!(unique.len(), registered.len(), "a case is registered twice");
    let (runner, helpers) = ignored_functions();
    let unregistered: Vec<_> = runner.difference(&unique).collect();
    let missing: Vec<_> = unique.difference(&runner).collect();
    assert!(
        unregistered.is_empty() && missing.is_empty(),
        "ignored but not registered: {unregistered:?}; registered but not ignored: {missing:?}"
    );
    let expected: BTreeSet<String> = HELPERS.iter().map(|name| (*name).to_string()).collect();
    assert_eq!(helpers, expected, "the output capture helpers changed");
}
