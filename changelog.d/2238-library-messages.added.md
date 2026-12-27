- An application that uses the Rust library can receive its messages, such as a checkpoint that
  failed or a slow commit, with a level, in place of standard error:
  `tripletrail::messages::set_handler` (#2238). See [Messages](docs/library.md#messages).
  Without a handler nothing changes.
