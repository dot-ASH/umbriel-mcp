# Security

umbriel-mcp lets an agent see and control your desktop, so problems that let it do more than its
profile allows, act without the approval it should ask for, or install an untrusted release are
taken seriously.

## Reporting

Report privately through
[GitHub's security advisories](https://github.com/dot-ASH/umbriel-mcp/security/advisories/new).
Please do not open a public issue. Include the umbriel-mcp version, the profile, the harness, and
the steps or tool calls that show the problem.

This is a personal project maintained in spare time: expect an answer within a couple of weeks,
and a fix in the next release once the problem is confirmed.

## In scope

- A profile allowing something it should refuse, such as starting a program under `no-exec` or
  any change under `read-only`.
- A config change or program launch written without your approval, or an approval the model can
  answer itself.
- Input landing outside the window it was aimed at, or any tool acting while the session is locked.
- `umbriel-mcp update` or `install.sh` accepting a release whose `SHA256SUMS` is not signed by the
  release key.

## Out of scope

- What an agent does with the authority you gave it. `full` is full control of your desktop, and
  `no-exec` is not a sandbox: an agent that can type into a terminal can run commands.
- Text on screen or in the clipboard reaching the model; that is what the screen and clipboard
  tools are for.
- Bugs in Umbriel itself, which belong to the [Umbriel project](https://docs.noctalia.dev/umbriel/).

## Supported versions

Only the latest release gets fixes. Update with `umbriel-mcp update`.
