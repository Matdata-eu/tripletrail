- The files of the web UI and of the tools app no longer count for a caller's `requestsPerMinute`,
  `burst` and `maxConcurrent`: a limit on anonymous callers left the pages half loaded, as one page
  is some fifty files. Requests for data count as before. The example in the reference now has
  limits under which the Map and Search pages load (#1805).
