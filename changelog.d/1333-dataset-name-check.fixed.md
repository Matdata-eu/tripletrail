- A dataset or alias name from `serve`'s `--dataset`, `--attach`, `--alias`, `--pack` or its
  configuration file, or from `load --dataset`, now goes through the admin API's name check
  (#1333). A name such as `$`, `~` or `a/b` used to load a dataset that no URL reached, and
  `load --dataset ../x` wrote outside the location. Now `serve` and `load` stop with a
  message that names the option and, for a name from the file, the file.
