- Request bodies sent in chunks are read more strictly: the lines between the chunks have a limit, a body
  that is cut or not valid is refused with `400`, and the rest of a body that is not read is dropped.
