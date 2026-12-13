- Changing a property of a generated shape on the Shapes page no longer freezes the value list and
  counts the generator found in the data (`sh:in`, `minCount`, `maxCount`) into the own shapes:
  the own file gets only the changed constraint, the readers keep taking the profile from the
  generated shape (a single-valued key stays single), and the page marks those constraints as
  found in the data (#1186). Own files saved before keep the lists and counts they copied: remove
  them on the Shapes page (**Remove** in the property's Constraints) to let them follow the data
  again.
