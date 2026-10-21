# Parse Blender's complete guarded-allocator report from one workload log.
#
# Usage: awk -v marker='PROBE_OK mode=<case> reps=<n>' -f measure_unfreed_parse.awk LOG
#
# The workload prints `marker` as one exact line after its core operation, and Blender prints the
# report on process exit only when blocks remain unfreed. A run without the marker did not
# complete, so its missing report is not evidence of zero: it fails with status 3. A completed
# run without a report means zero; once the report marker appears, the complete report must be
# unique and well-formed (status 2 otherwise). Output is "count bytes".
BEGIN {
  reports = 0
  invalid = 0
  completed = 0
  if (marker == "") {
    print "ERROR: measure_unfreed_parse.awk requires -v marker=<completion marker>" > "/dev/stderr"
    usage_error = 1
    exit 2
  }
}

$0 == marker {
  completed = 1
  next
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
  # POSIX awk runs END after `exit` in BEGIN; keep the usage failure's status.
  if (usage_error)
    exit 2
  if (!completed) {
    print "ERROR: workload completion marker missing (" marker "); the run did not complete" > "/dev/stderr"
    exit 3
  }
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
