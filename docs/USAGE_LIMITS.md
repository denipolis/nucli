# Usage limits

The usage limits status chip shows how much of an agent plan's limits (5-hour, 7-day, daily or monthly) the account has used. It is off until you turn it on.

Some agents keep these limits in local files. Others report them only through their online API: for those, Nucli reads your usage with the sign-in token the agent itself saved. The token is never stored, refreshed, logged or sent anywhere other than the agent's own provider. Turning the chip off stops all requests.

| Agent | Source | Network | Token |
|---|---|---|---|
| Claude Code | 5-hour, 7-day and the per-model weekly limits a plan has (`7d opus`, `7d sonnet`) from `https://api.anthropic.com/api/oauth/usage`, asked with `curl` at most once per interval (see How often) per Claude Code config folder while Claude Code runs in a tab. Not asked for a tab whose agent profile points Claude Code at another API (`ANTHROPIC_BASE_URL` outside anthropic.com, or `ANTHROPIC_API_KEY` or `ANTHROPIC_AUTH_TOKEN` in its environment), since that tab does not use the plan | Yes, Anthropic only | Claude Code's saved sign-in: the Keychain item `Claude Code-credentials` on macOS (with `-` and the first 8 hex digits of the config folder's SHA-256 for a custom config folder), else `<config>/.credentials.json`. An expired token is skipped. The token goes to `curl` on standard input, never on the command line. |
| Codex | The `rate_limits` of the latest `token_count` event in the session's rollout file (`~/.codex/sessions`). While those numbers are missing, older than the interval or from before a reset, and for a profile without a running tab, `https://chatgpt.com/backend-api/wham/usage`, at most once per interval; the later of the two counts | Only while the rollout has no current numbers, OpenAI only | `auth.json` in Codex's config folder (`tokens.access_token`, `tokens.account_id`), only for the online request. A token whose own expiry (`exp`) has passed is skipped. |
| Gemini CLI | The daily request quota of the current model (or the most used one) from `https://cloudcode-pa.googleapis.com/v1internal:retrieveUserQuota`, after `:loadCodeAssist` for the account's Code Assist project id, at most once per interval. Shown as `1d` | Yes, Google only | `oauth_creds.json` in Gemini CLI's config folder (Google sign-in only; API keys show nothing). An expired token is skipped. |
| Antigravity CLI | The weekly quota of the group of the current model's family (`Gemini Models`, `Claude Models`) from `agy usage --json`, run at most once per interval per config folder. Shown as `7d` | Through `agy` itself, Google only | None: `agy` uses its own sign-in, and Nucli reads only its output |
| pi | When pi's last reply came from a Claude plan (`anthropic`) or a ChatGPT plan (`openai-codex`) sign-in: the same Anthropic or OpenAI usage endpoint as above. From a GitHub Copilot sign-in (`github-copilot`): the monthly premium requests from `https://api.github.com/copilot_internal/user` (or the GitHub Enterprise host), shown as `1mo`. At most once per interval | Yes, Anthropic or OpenAI only | The `access` token of that provider in `auth.json` in pi's config folder (`~/.pi/agent`); for GitHub Copilot the GitHub token (`refresh`), which does not expire. An expired Claude or ChatGPT token is skipped. For ChatGPT, the account id is read from inside the token. |
| opencode | When opencode is signed in with a Claude plan (`anthropic`) or a ChatGPT plan (`openai`), the Claude one first: the same Anthropic or OpenAI usage endpoint as above, at most once per interval | Yes, Anthropic or OpenAI only | The `access` token of that provider in `auth.json` in opencode's data folder (`~/.local/share/opencode`, or `$XDG_DATA_HOME/opencode`). An expired token is skipped. |

Other agents (Qwen Code, Copilot CLI, Amp, Droid, Cursor Agent, crush, goose) do not report 5-hour and 7-day limits, so the chip does not show for them.

## How often

Every account is asked every 5 minutes. **Refresh every** in Settings › Usage limits (`limits.refresh_minutes`) changes that for all of them, from 1 minute to a day. A change counts at once: when the last request is older than the new interval, the next one follows within a second.

- The numbers of a Codex tab come from its rollout with every reply. OpenAI is asked at the interval once the last ones are older than it, or at once when a limit has reset since.
- After a refused or failed request the wait doubles with each further failure, up to an hour (with 5 minutes: 10, 20, 40, 60; with 1 minute: 2, 4, 8, 16, 32, 60). An interval above an hour stays as it is. A success returns to the interval. A provider may refuse requests that come every minute; the numbers are then older than the interval.
- The refresh button in the panel of the title bar's usage button asks every account that Nucli reads now, also during such a wait. An account asked less than a minute ago follows when that minute is over; until the numbers are there, a ring turns in place of the button.
- Numbers count as stale once they are 10 minutes older than the interval.
- A window of a paired computer shows what that computer read, at that computer's interval, and asks nothing itself: its panel has no refresh button. The tabs of that computer never change the numbers of this one.

## Profiles without a running tab

The usage button in the title bar lists every agent profile. While the usage limits chip is on, Nucli asks for the numbers of profiles without a running tab at the same interval, with the same requests as in the table and the same sign-in tokens, for Claude Code, Codex, Gemini CLI, Antigravity CLI, pi and opencode. Antigravity CLI is run as `agy usage --json`. pi and Gemini CLI use the provider and model of the profile's last reply. Nothing is asked while the chip is off.

- Codex numbers from a rollout carry the time of the line they were read from (the line's own timestamp, else the time of the last reply Nucli parsed), never the time Nucli looked. Asking OpenAI starts no Codex session and uses none of the plan.
- Codex keeps its access token fresh only while it runs. When the token has expired, or Codex keeps its sign-in outside `auth.json` or uses an API key, a profile without a running tab shows its last numbers as stale, with their age, until Codex runs again.
- A Claude Code profile that points at another API is not asked, as for a tab.
- One request runs per config folder at a time. A failed request keeps the old numbers and marks them stale.
- The last numbers of each profile are saved in `usage.json` in Nucli's data folder: the limits with their reset times, when they were seen, until when the profile is limited, and the last model and provider names. A token is never written. The file is read again at the next start, so numbers show with their age before the first request returns.
- Nothing is written into an agent's own folders and no agent hook is installed.
