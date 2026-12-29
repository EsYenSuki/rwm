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
| W10 X11 refactor coupling audit | `local/PSU-LLM2/psu-qwen` | `ses_d432d2318ffebdGbVlmR2KRTfk` | unknown | unknown | Read-only worker; Phase 2 pre-planning. |
| W11 Picom liquid-glass/FBO/sampling/damage audit | `local/PSU-LLM2/psu-qwen` | `ses_d432d2320ffecaOT77hKTyc07D` | unknown | unknown | Read-only worker; strength-6 row corrected by orchestrator. |
| W12 Picom transitions/C2/workspace zoom audit | `local/PSU-LLM2/psu-qwen` | `ses_d432d231fffemO6c39DpG28VyJ` | unknown | unknown | Read-only worker; Phase 2 pre-planning. |
| W13 Framework tradeoff evidence | `local/PSU-LLM2/psu-qwen` | `ses_d432d231cffefmEfWq608cCemW` | unknown | unknown | Read-only worker; system/cache/repo facts only. |
| W14 Rendering/presentation/DRM/input tradeoffs | `local/PSU-LLM2/psu-qwen` | `ses_d432d2319ffeoZssKARbfg6gRY` | unknown | unknown | Read-only worker; facts only. |
| Phase 2 architecture planning (single authorized OpenAI invocation) | `openai/gpt-6.1-terra` | `ses_d43253970ffeFk4DQQTdgJXeQ6` | unknown | unknown | Planning only from provided reports; no repo exploration/tools/writes/ops/implementation. Session ended after response. No further OpenAI calls without escalation rule + independent non-OpenAI review. |
| W15 independent Phase 2 plan review | `local/PSU-LLM2/psu-qwen` | `ses_d432344a3ffeUUvSutD4Y5EYhK` | unknown | unknown | Read-only review; approve-with-changes; all must-fixes integrated. |
| W16 Phase 3.0 X11 fixtures/evidence | `local/PSU-LLM2/psu-qwen` | `ses_d431f2a1bffewy4h61LVUAEny6` | unknown | unknown | Implementation worker on `refactor/phase3-fixtures`; isolated Xvfb only. |
| W17 Phase 3.1 pure core extraction | `local/PSU-LLM2/psu-qwen` | `ses_d431f2a18ffeujsn134sfRLoH4` | unknown | unknown | Implementation worker on `refactor/phase3-core`. |
| W16 fixture follow-up review fixes | `local/PSU-LLM2/psu-qwen` | `ses_d431f2a1bffewy4h61LVUAEny6` (call 2) | unknown | unknown | Follow-up on same worker session after orchestrator review found selector/parse/drift-check defects in `d28a3ee`. |
| Phase 4 primary implementation worker (current) | `opencode/deepseek-v4.1-flash-free` | current subagent session | unknown | unknown | User replaced prior PSU Qwen instruction: general work now OpenCode DeepSeek V4.1 Flash Free. Limited fallback: PSU Dot Blue Claude Haiku 5.5, then PSU Qwen. Retry DeepSeek at next active work after 5h from quota error; PSU after 00:00 local UTC+7. No Gemini; no other model delegation; parent handles wiki. |
| Phase 4.1 takeover worker (DeepSeek limit fallback) | `local/anthropic/claude-haiku-5.5` ("PSU Claude Haiku 5.5") | `ses_d3e8d6cf9ffe8AdmdKrhDYAiOw` | unknown | unknown | Took over paused Qwen/DeepSeek Phase 4.1 uncommitted work after OpenCode DeepSeek V4.1 Flash Free quota limit. Committed in scoped commits `7ddc460`, `28b24e5`, `72c3b6a`. No delegation. Retry order: DeepSeek after 5h during active work, then PSU Haiku, then PSU Qwen; PSU reset 00:00 local UTC+7. |

## Policy notes

- No OpenAI model was invoked by this Phase 1 orchestrator or workers.
- Fallback `opencode/deepseek-v4.1-flash-free` was not needed for workers; orchestrator runs on it.
- Phase 1 workers W01–W09 completed one read-only dispatch each; Phase 2 pre-planning workers W10–W14 completed one read-only dispatch each on `local/PSU-LLM2/psu-qwen`; no worker follow-ups; all tokens/cost unknown.
- Single user-authorized OpenAI planning invocation was used once: `openai/gpt-6.1-terra` session `ses_d43253970ffeFk4DQQTdgJXeQ6` for Phase 2 planning only from concise reports; no tools/repo exploration/writes/ops/implementation; architect session ended after response. No other OpenAI use is authorized except genuine architectural escalation after attempted resolution + independent non-OpenAI review.
- If any worker is followed up, append a row with its model/session and call count; mark tokens/cost unknown unless explicitly available.
