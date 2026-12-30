# Local files and build outputs

Follow the user's instructions about tools, paths, retention and cleanup. For read-only tasks, leave files and running processes untouched.

- Reuse compatible tools, build outputs and unchanged inputs. When building, reuse the workspace's configured output location unless isolation is needed. Keep scripts, datasets, reports and deliverables out of build directories such as `renderer/target`.
- When temporary files are needed, use a task-specific directory for disposable previews, test worlds and intermediate files. Reuse filenames there when earlier versions are unnecessary. Keep editable projects, their inputs and final outputs outside it. Avoid copying whole worlds or workspaces when a smaller sample suffices.
- Check ownership and current use before changing existing files. Git-ignored locations such as `renderer/results` and `LOCAL_*` can hold unique work. Protect source data, saves, project dependencies, credentials, publication state and rollback backups. Leave other agents' files, shared caches and active builds alone.
- At completion, close temporary resources you started and remove only your own confirmed disposable files that are no longer in use. Avoid blanket cleanup. If ownership or reproducibility is uncertain, keep the files.
- When archiving, preserve relative paths and the inputs needed to reopen or reproduce the work. Keep private data separate from shareable artifacts. Verify archive contents and readability before removing any originals within the user's authorized scope.
