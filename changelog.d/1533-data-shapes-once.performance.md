- Shapes held in the data are read once after a write, however many requests ask for them at the same
  time. Before, each request read them itself. With 2,000 shapes, eight requests at once now take 19%
  less time.
