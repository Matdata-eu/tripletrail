- The Records page edits cells in its grid (**Edit cells**): arrow keys and Enter to edit, Esc to
  cancel, the form's editors per key, a bar with the pending changes, Save with a diff preview
  first, then one batch through `POST /{ds}/api/batch` (each record under its ETag, refused rows
  marked with the server's words), and Undo of the last save (#1153).
