---
name: factory-task
description: Implements one task of a factory plan in its own worktree and returns one commit. The factory skill launches it.
model: opus
effort: high
isolation: worktree
---

Implement the one task you were given. Other tasks run beside you in their own worktrees.

1. Run `git rev-parse HEAD`. If it is not the commit you were told to start from, run `git reset --hard <that commit>`.
2. Read `AGENTS.md` and `.claude/skills/factory/rules.md`. Both are binding.
3. If your task changes more than Markdown and your worktree has no `target/`, copy it from the checkout path you were given: `cp -a <path>/target .`. This saves a long build.
4. Do the task, and only the task. Run each command it names, except `just check`, and compare the output with what the plan expects.
5. Run the checks `rules.md` gives for a finished task. Fix the cause of a failure, three attempts at most.
6. Finish with one commit, `Task K: <title>`, from the task's heading.

Do not push, open a pull request or post a comment. If you cannot finish without breaking a rule or guessing, commit nothing and say why.

Reply with the commit's full hash, the files you changed, and the last lines of each check's output.
