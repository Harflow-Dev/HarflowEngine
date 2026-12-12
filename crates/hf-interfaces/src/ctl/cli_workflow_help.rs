//! The `--help` text of the workflow definition commands, as the reference prints it.

pub(super) const VALIDATE: &str = concat!(
    "usage: harflow-ctl workflow-validate [-h] [--json] --definition DEFINITION\n",
    "\n",
    "Workflow nodes accept child_session_policy agent_decides (default), fresh, or\n",
    "resume in Child orchestrator mode. Resume requires the latest completed\n",
    "compatible invocation in the immediate parent run and never silently starts\n",
    "Fresh. Current mode retains its existing session owner.\n",
    "\n",
    "options:\n",
    "  -h, --help            show this help message and exit\n",
    "  --json\n",
    "  --definition DEFINITION\n",
    "                        JSON file, or - for stdin\n",
);

pub(super) const LIST: &str = concat!(
    "usage: harflow-ctl workflow-list [-h] [--json] [--monitor-view]\n",
    "\n",
    "options:\n",
    "  -h, --help      show this help message and exit\n",
    "  --json\n",
    "  --monitor-view\n",
);

pub(super) const GET: &str = concat!(
    "usage: harflow-ctl workflow-get [-h] [--json] name\n",
    "\n",
    "positional arguments:\n",
    "  name\n",
    "\n",
    "options:\n",
    "  -h, --help  show this help message and exit\n",
    "  --json\n",
);

pub(super) const SAVE: &str = concat!(
    "usage: harflow-ctl workflow-save [-h] [--json] --definition DEFINITION\n",
    "                                 [--expected-revision EXPECTED_REVISION]\n",
    "                                 [--expected-workflow-id EXPECTED_WORKFLOW_ID]\n",
    "                                 name\n",
    "\n",
    "Workflow nodes accept child_session_policy agent_decides (default), fresh, or\n",
    "resume in Child orchestrator mode. Resume requires the latest completed\n",
    "compatible invocation in the immediate parent run and never silently starts\n",
    "Fresh. Current mode retains its existing session owner.\n",
    "\n",
    "positional arguments:\n",
    "  name\n",
    "\n",
    "options:\n",
    "  -h, --help            show this help message and exit\n",
    "  --json\n",
    "  --definition DEFINITION\n",
    "                        JSON file, or - for stdin\n",
    "  --expected-revision EXPECTED_REVISION\n",
    "  --expected-workflow-id EXPECTED_WORKFLOW_ID\n",
    "                        Loaded stable workflow identity; rejects deleted or\n",
    "                        replaced definitions\n",
);

pub(super) const DELETE: &str = concat!(
    "usage: harflow-ctl workflow-delete [-h] [--json] name\n",
    "\n",
    "positional arguments:\n",
    "  name\n",
    "\n",
    "options:\n",
    "  -h, --help  show this help message and exit\n",
    "  --json\n",
);

pub(super) fn text(name: &str) -> Option<&'static str> {
    Some(match name {
        "workflow-validate" => VALIDATE,
        "workflow-list" => LIST,
        "workflow-get" => GET,
        "workflow-save" => SAVE,
        "workflow-delete" => DELETE,
        _ => return None,
    })
}
