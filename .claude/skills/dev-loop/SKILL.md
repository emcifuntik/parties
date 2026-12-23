---
name: dev-loop
description: Runs a development task through the designer → implementer → reviewer agent loop until the reviewer approves or three review rounds are used. Use when the user asks to implement, build, add or fix something non-trivial in this repo, or invokes /dev-loop with a task.
argument-hint: <task description>
---

# Dev loop

Task: $ARGUMENTS

You are the orchestrator. You scope the task, hand it to the three project agents in order, carry findings between
them, and decide when the loop ends. You do not write the code or the design yourself: the review is only
independent if the reviewer is checking someone else's work.

The agents are project subagents in `.claude/agents/`. Start them with the Agent tool: `subagent_type: designer`,
`implementer`, `reviewer`. Each starts with no memory of this conversation, so everything it needs must be in the
prompt you give it or in a file you point it to.

```text
brief ─► [designer] ─► implementer ─► reviewer ─► APPROVE ─► close
          UI only            ▲            │
                             └── findings ┘   at most 3 review rounds
```

## 1. Brief

Write the brief before starting any agent. Use [brief-template.md](brief-template.md). It contains the goal, the
scope (crates and files), testable acceptance criteria, what is out of scope, the section of `docs/architecture/`, and whether
this is a UI task.

- Read the relevant section of the documents yourself first; the criteria come from it and from the user's request.
- Each criterion must be checkable: by a test, by the gate, by reading a specific piece of code, or by a named
  manual check. "Works correctly" is not a criterion.
- Check the task against `12-decisions.md` and what the user decided in the conversation. If it goes against either,
  tell the user and ask whether to proceed.
- If something that changes the outcome is undecided and you cannot settle it from the documents or the code, ask
  the user once, before the loop starts. Otherwise state your assumption in the brief and go.

Show the user the brief in a few lines and continue; do not wait for approval unless you asked a question.

## 2. Design — UI tasks only

A UI task is one that adds or changes a layout the user sees: a page, a panel, a dialog, a new control. A corrected
text or a fixed bug in an existing control skips this step, and so does everything else.

Start `designer` with the brief. It works in the files of `design/` through Mazok and writes
`docs/design/specs/<feature>.md`. When it returns:

- If it reports open questions that change the layout, put them to the user before implementing.
- If it flagged "needs new lurq component", tell the user: that is work outside this repo.
- If Mazok was unavailable, stop the loop and report. Do not let the implementer improvise the UI.

Add the spec path to the brief.

## 3. Implement

Start `implementer` with the full brief. Keep its agent id: fix rounds go back to the same agent so it keeps its
context.

When it returns, read its report. `STATUS: blocked`, a red gate, or a contradiction it raised means you deal with
that first (re-scope, ask the user) instead of sending the work to review.

## 4. Review

Start a **fresh** `reviewer` each round. Give it:

- the brief (and spec path),
- the list of changed files from the implementer's report,
- from round 2 on, the previous round's findings, verbatim.

Do not give it the implementer's explanation, test claims or your own opinion of the change. A reviewer handed a
conclusion tends to confirm it.

## 5. Fix and repeat

On `CHANGES_REQUESTED`, send the findings to the same implementer (SendMessage to its agent id), verbatim, with
blockers and majors marked as required. Minors: required when they are cheap, otherwise list them for the user at
the end.

If the implementer disputes a finding, read the code and decide. If you cannot decide from the code and the
documents, it goes to the user. Do not drop a disputed finding silently and do not overrule the reviewer without a
reason you can state.

Then go back to step 4. **At most three review rounds.** If the third round still ends in `CHANGES_REQUESTED`,
stop: report what was achieved, the remaining findings, and your read on why it is not converging (unclear
criterion, wrong approach, task too large). Do not start a fourth round on your own.

## 6. Design check — UI tasks, when the app can run

Once the reviewer approves a UI change, take a picture of the affected screen (`glass_shell --capture`, which opens
without the focus and not on the main monitor) and start `designer` with it and the spec path, asking for a design check. Its differences go to the implementer
like review findings, and the result is reviewed again. This counts toward the three rounds. If no picture could
be taken, say in the final report that the visual match was not verified.

## 7. Close

1. Run `pwsh scripts/gate.ps1` yourself, with the change's own tests. Do not run the whole suite. Do not report on the strength of an agent's claim.
2. Report to the user: what changed (files), the verdict and how many rounds it took, the gate summary, any step
   that was skipped or could not be verified, minors left open, and anything agents noticed outside the scope.
3. Commit the finished change on the branch of the work and push it there, never to `main`. Read what GitHub's run of
   the whole suite says and fix what it finds.
4. Remove the worktrees, branches and build directories the loop made.

## Rules for the orchestrator

- One writer at a time. Never run two implementers, or an implementer and a designer, on overlapping files.
- Never invent an agent's result. If an agent failed or returned nothing usable, say so and re-run it or stop.
- An agent's report is a claim. Check the parts that matter (gate result, files actually changed) before relying
  on them.
- A task too large for one loop (more than one crate's worth of new behaviour, or criteria that do not fit on a
  screen) gets split into several loops, run one after another. Tell the user the split before starting.
- The reviewer needs a diff to see everything that changed: give it the commit the change started from.
- Agents that run at the same time get separate worktrees and target directories; sccache shares what both compile. No
  more than two builds at once: the owner uses this machine.
