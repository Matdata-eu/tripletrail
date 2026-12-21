- The dataset profile is made once per data version and options, also when several requests ask
  for it at once (#1468): after a start, the first class list in Search or Explore waits for the
  map warm-up's profile instead of making a second one beside it. On a store of eight countries'
  RINF data the first class list takes 29 s (was 33 s); the profile alone takes 26 s.
