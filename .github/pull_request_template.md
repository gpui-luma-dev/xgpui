## What and why

Describe the problem and what this change improves. Link related issues.

## Verification

Describe the checks you ran and their results. For rendering changes, include
the OS, GPU and backend tested, plus screenshots when useful.

## How to test

Paste at the repository root in Bash (Git Bash on Windows). Returns to your
branch at the end.

```bash
git fetch origin && git switch --detach origin/<branch> \
  && cargo test --locked -p <crate> \
  && just <lab> <view>; git switch -
```

- [ ] What to look for in each view
