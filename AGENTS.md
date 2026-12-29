# Agent instructions

## Agent skills

### Issue tracker

Issues and specs live as Markdown files under `.scratch/`. See `docs/agents/issue-tracker.md`.

### Domain docs

Single-context domain documentation uses a root `GLOSSARY.md`; ADRs go in `docs/adr/` once the first one is recorded. See `docs/agents/domain.md`.

## Releases

Whenever the user asks for release steps, follow `docs/releasing.md` and always include step 7,
"Update the landing page". Fetch <https://umbriel-mcp.sakirashker.com> first to see which version
and claims it shows, then write out the concrete page edits for the new version: the badge, the
tool count from `TOOL_ACCESS` in `src/tool_policy.rs`, each page claim that a `CHANGELOG.md`
entry makes wrong together with its replacement wording, and release notes covering every version
since the one the live page shows.
