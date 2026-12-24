- An online compaction (`POST /$/compact/{ds}`) no longer gives up because several clients write
  without a pause. At the switch to the new data it waited for updates that were themselves
  waiting for the compaction (#1616).
