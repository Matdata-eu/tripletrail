- The Import page and the CSV import of Records also read numbers with a decimal comma when some have
  points between their thousands, such as `1.234,56`, and name such columns in a file with commas
  between its cells when their numbers can't be thousands, such as `"1,5"` (#2279).
