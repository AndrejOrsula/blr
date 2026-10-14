# Parse Blender's complete guarded-allocator report. A missing report means zero;
# once its marker appears, the complete report must be unique and well-formed.
BEGIN {
  reports = 0
  invalid = 0
}

{
  if (!index($0, "Not freed memory blocks:"))
    next

  reports++
  offset = ($1 == "Error:") ? 2 : 1
  if (NF != offset + 9 ||
      $(offset) != "Not" || $(offset + 1) != "freed" ||
      $(offset + 2) != "memory" || $(offset + 3) != "blocks:" ||
      $(offset + 5) != "total" || $(offset + 6) != "unfreed" ||
      $(offset + 7) != "memory" || $(offset + 9) != "MB") {
    invalid = 1
    next
  }

  count_token = $(offset + 4)
  if (count_token !~ /^[0-9]+,$/) {
    invalid = 1
    next
  }
  mb_token = $(offset + 8)
  if (mb_token !~ /^[0-9]+([.][0-9]+)?$/) {
    invalid = 1
    next
  }
  count_value = substr(count_token, 1, length(count_token) - 1) + 0
  bytes_value = int((mb_token + 0) * 1048576)
}

END {
  if (reports == 0) {
    print "0 0"
    exit 0
  }
  if (reports != 1 || invalid) {
    print "ERROR: malformed or ambiguous guarded-allocator report" > "/dev/stderr"
    exit 2
  }
  printf "%d %d\n", count_value, bytes_value
}
