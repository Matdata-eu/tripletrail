- Windows (#1100): saving a dataset's own shapes, installing a pack, and the store's backup,
  copy and restore steps no longer fail with `Access is denied (os error 5)`. A written file
  is now flushed through a handle opened for writing, which Windows requires. See
  [Shapes](docs/server.md#shapes).
