# Model usage

No fabricated token or cost data. Model discovery returned no pricing for the local provider models, so all cost fields are `unknown`. Subagent tool responses did not expose token counts, so worker tokens are `unknown`.

| Role | Model | Session/call | Tokens | Cost | Notes |
| --- | --- | --- | --- | --- | --- |
| Initial session bootstrap / policy handoff | `openai/gpt-6.3-astra` | parent session (ID not provided) | unknown | unknown | Attributed in parent task brief; occurred before this Phase 1 orchestrator session. Not called by this session. |
| Phase 1 orchestrator | `opencode/deepseek-v4.1-flash-free` (current runtime model) | `ses_d4338f702ffe2Su56IiAHg7J2s` | unknown | unknown | Non-OpenAI; orchestrator/integrator. |
| W01 X11 client/monitor state | `local/PSU-LLM2/psu-qwen` | `ses_d4338069cffeEYNc3H0IS4CbUi` | unknown | unknown | Read-only worker, one dispatch. |
| W02 X11 layouts/policies | `local/PSU-LLM2/psu-qwen` | `ses_d4338069bffeAZXyyf6KwkyYdf` | unknown | unknown | Read-only worker, one dispatch. |
| W03 X11 input | `local/PSU-LLM2/psu-qwen` | `ses_d43380697ffeQxiruYS23AN8nb` | unknown | unknown | Read-only worker, one dispatch. |
| W04 X11 UI rendering | `local/PSU-LLM2/psu-qwen` | `ses_d4338068bffeaMqjq7tDJnVXFp` | unknown | unknown | Read-only worker, one dispatch. |
| W05 X11 config/IPC/animations/optimization | `local/PSU-LLM2/psu-qwen` | `ses_d43380689ffe26LpuyQdOYYJTe` | unknown | unknown | Read-only worker, one dispatch. |
| W06 Picom hooks/atoms in rwm | `local/PSU-LLM2/psu-qwen` | `ses_d43380685ffexI3tI70Y1Co0yY` | unknown | unknown | Read-only worker, one dispatch; external paths initially gated. |
| W07 Wayland refactor inventory | `local/PSU-LLM2/psu-qwen` | `ses_d43380683ffehcJW5U13Cdrgn2` | unknown | unknown | Read-only worker, one dispatch. |
| W08 Wayland prior impl/hardware | `local/PSU-LLM2/psu-qwen` | `ses_d43380680ffeOE7xKGQFeoOn95` | unknown | unknown | Read-only worker, one dispatch. |
| W09 Picom source/config/shaders | `local/PSU-LLM2/psu-qwen` | `ses_d4337ae48ffeQc7CC3Uee6XoE8` | unknown | unknown | Read-only worker, one dispatch after user confirmed paths. |

## Policy notes

- No OpenAI model was invoked by this Phase 1 orchestrator or workers.
- Fallback `opencode/deepseek-v4.1-flash-free` was not needed for workers; orchestrator runs on it.
- All nine workers W01–W09 completed one read-only dispatch each; no follow-up/follow-up model calls were made; all tokens/cost remain unknown.
- If any worker is followed up, append a row with its model/session and call count; mark tokens/cost unknown unless explicitly available.
