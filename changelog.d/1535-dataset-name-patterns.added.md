- The auth configuration's `datasets` takes name patterns such as `net*`, which cover every
  dataset and alias whose name starts with the rest; an exact entry wins, then the longest
  pattern. Keys and users may be limited to patterns too. A dataset's admins may now also
  create datasets of names they administer, swap their aliases (the alias and its new target
  both theirs) and upgrade or change entailment, and `/$/tasks` and `/$/backups-list` show
  them their own. So one application on a shared server can build into a fresh dataset, swap
  its alias and drop the old one, and nothing of anyone else's (#1535).
