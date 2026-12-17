- Generated shapes give `sh:maxCount 1` in a class larger than the profile's sample when no
  instance has two values of the property, so such keys are single in the REST API and the edit
  forms and sort on the Records page. On the tripletrail store the check is one id scan per
  property (about 70 ms more for a million records with five keys); the dataset profile gives
  it as `maxCountAll` (#1293).
