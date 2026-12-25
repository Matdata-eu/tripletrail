- Language tags are given in the form of RFC 5646, as Jena and Fuseki do: `en-GB`, `zh-Hant-TW`. This
  goes for `LANG()` and for every format of an answer or an export. They came back in lower case. A
  filter that compares with a lower-case tag, such as `LANG(?l) = "en-gb"`, no longer matches:
  write `"en-GB"`, or use `langMatches`, which ignores case. Tags without a region or script (`en`,
  `nl`) don't change, and stored data needs no reload (#2073).
