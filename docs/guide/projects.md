# Projects

The **Projects** tab lists the packages and builds your development tools left inside each project: `node_modules`,
`.next`, Cargo and Maven `target`, Gradle and Xcode `build`, Python virtual environments, `Pods`, `obj`, Unity's
`Library`… The tools can create all of them again.

By default it shows the projects you have **not used for over a month**. Change the filter to see the others, press
**Select these**, and continue with the [preview](./cleaning) as usual.

## When a project counts as used

OpenDisk takes the most recent of: a change to one of the project's own files, a movement in its git history (commit,
checkout, pull) and a change at the top of its package or build folders (an install, a build). Running a program without
changing anything may not leave a trace, so check the list before cleaning.

A project is a git repository, or the folder that holds the packages when there is none. Worktrees and repositories
inside another one count as separate projects.

## What is never listed

A folder called `build` can be your work, so the name is not enough. OpenDisk also needs:

- the file that describes the project next to it (`package.json`, `Cargo.toml`, `build.gradle`…);
- for ambiguous names, something inside that only the tool writes;
- for `node_modules`, a lockfile, so the same versions come back;
- **no file inside committed to git**, and for ambiguous names git must ignore the folder. If git cannot answer, the
  folder is kept.

Hidden folders at the top of your home folder, `~/Library` and apps are not searched: the `node_modules` there belong
to installed programs. Everything is checked again right before cleaning.

## Getting the packages back

Run the project's install command (`npm install`, `uv sync`, `pod install`…). You need a network connection, or the
tool's global cache: if you may work offline, don't clean both at once.

## From the terminal

```bash
opendisk projects --idle-days 30          # what is there
opendisk clean --rule project-node-modules --idle-days 90   # dry run
```
