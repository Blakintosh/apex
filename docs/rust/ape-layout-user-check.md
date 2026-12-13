# The APE layout: a five-task check with APE users

Apex's window now follows APE's: the Preview at the top of a left column, the asset list under it, the Filters under
that, and the open assets on the right. This is the check to run with three to five people who use APE every day,
to see whether it reads as familiar. It takes about ten minutes a person.

## Before you start

- Give them a build on their own Black Ops III install, with their own GDTs. A fixture hides the cases that matter
  (a long GDT list, a slow first load).
- Say only this: "This is a replacement for APE. Please do these five things as you would in APE. Think out loud."
- Do not point at anything, name a pane, or answer "where is…". If they are stuck for 30 seconds, note it and move on.
- Record the screen if they agree. Otherwise write down, for each task, the first place they click and what they say.

## The tasks

Read each one out as written. The asset names are examples: use ones from their own project.

1. **Find by name.** "Open the weapon called `ar_an94_zm`."
2. **Narrow to a type within a GDT.** "Show me only the xanims in the GDT `ar_an94`."
3. **Find by value.** "Find the xmodels that have `nocastshadow` set to 1."
4. **Switch between two open assets.** "Open a second asset, then go back to the first one without closing either."
5. **Preview a model.** "Open any xmodel and look at it from the other side."

Then ask: "Clear what you filtered, so the whole list is back."

## What to write down

For each task:

| | |
|---|---|
| First click | Which pane, and which control |
| Steps | Clicks and keystrokes to finish (count them from the recording) |
| Stuck | Where they stopped, and for how long |
| Said | Their words, as close to verbatim as you can |

And once at the end, in their words: what felt the same as APE, what felt different, and what they looked for and
did not find.

## What good looks like

- Task 1 to 3 start in the Filters box at the bottom left, without a search for it.
- No task takes more steps than the same task in APE (name: click, type; type in a GDT: two lists, two ticks; value:
  the Values list, a key and a value; switching: one click on a tab; preview: one click on a row).
- Nobody asks where the preview went, or waits for something to stop moving before they click.

## What APE does, for comparison

Measured on APE itself (2026-12-01), not from memory:

- The Name filter narrows the list as it is typed, with no Enter.
- Each of Name, Types, GDTs and Values has a checkbox that switches it off without losing its text. The rows that are
  on apply together.
- Types and GDTs each open a list, by name, with a tick beside each; Values opens key, comparison and value.
- One click on an asset opens it in the current tab. APE has no Clear button: Apex's is an addition.
- The status bar shows only "shown / total".

Where Apex differs on purpose: a click opens the asset in a preview tab that the next click reuses (a double click
or Enter keeps it), Ctrl+P goes to any asset by name, every edit can be undone, Compare puts two assets side by
side, and Find assets with this value (a right-click on a property, or an open asset's More actions menu) fills the Values
filter from that property.
