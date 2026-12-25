- REST and OGC API: a record or feature read and sent back with `PUT` stays as it was. Its values
  that no read shows, such as a geometry or an address on a blank node without a shape, were
  deleted without a word. A `PUT` that would still delete such data, by changing an object with more
  below it than the record gives, is refused with a 422 that names the key. Values sent back as
  they were read also keep their form (`1.50`) and their graph (#2002).
