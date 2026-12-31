# GitHub annotations and a job summary from a cargo-async-vet JSON report (schema 1). `$repo` is
# the repository's absolute path, and `$root` the workspace root's, or empty when it is unknown.

# A file of the report as a path in the repository, or null when it is outside.
def repo_path($repo; $root):
  if startswith("/") then .
  elif $root != "" then $root + "/" + .
  else null
  end
  | if . == null then null
    else
      reduce (split("/")[] | select(. != "" and . != ".")) as $part
        ([]; if $part == ".." then .[:-1] else . + [$part] end)
      | "/" + join("/")
      | if startswith($repo + "/") then .[($repo | length) + 1:] else null end
    end;

def command_data: gsub("%"; "%25") | gsub("\r"; "%0D") | gsub("\n"; "%0A");
def command_property: command_data | gsub(":"; "%3A") | gsub(","; "%2C");
def annotation($type; $properties; $text):
  "::\($type) \($properties | join(","))::\($text | command_data)";

def finding_text:
  [.message]
  + if (.chain | length) > 1 then ["call chain: " + (.chain | join(" -> "))] else [] end
  + [.help[] | "help: " + .]
  | join("\n");

def finding_annotation($repo; $root):
  (if .caller then .caller.file | repo_path($repo; $root) else null end) as $file
  | annotation(
      if .level == "error" then "error" else "warning" end;
      ["title=" + (.rule | command_property)]
      + if $file == null then []
        else
          ["file=" + ($file | command_property), "line=\(.caller.start[0])", "endLine=\(.caller.end[0])"]
          + if .caller.start[0] == .caller.end[0] then ["col=\(.caller.start[1])"] else [] end
        end;
      finding_text);

# Errors of the check first, then findings, at most `$limit` of each annotation type. A parameter
# named `$max` would also stand for `max` in the body.
def annotations($repo; $root; $limit):
  [.findings[] | select(.level == "error")] as $denied
  | [.findings[] | select(.level != "error")] as $warned
  | (.errors | length) as $errors
  | ([$limit - $errors, 0] | max) as $room
  | (.errors[:$limit][] | annotation("error"; ["title=" + ("async-vet (\(.kind))" | command_property)]; .message)),
    ($denied[:$room][] | finding_annotation($repo; $root)),
    ($warned[:$limit][] | finding_annotation($repo; $root)),
    ($errors + (.findings | length)
      - ([$errors, $limit] | min) - ([$denied | length, $room] | min) - ([$warned | length, $limit] | min)
      | select(. > 0)
      | annotation("notice"; ["title=async-vet"]; "\(.) more errors and findings aren't annotated; the step's log shows them all"));

# Text from the report is shown literally, and cut to `$n` characters of at most 4 bytes each, so
# that a summary stays well under GitHub's limit of 1 MiB per step.
def clip($n): if length > $n then .[:$n - 1] + "…" else . end;
def code($n): "`" + (clip($n) | gsub("[\r\n]+"; " ") | gsub("`"; "'") | gsub("\\|"; "\\|")) + "`";

# Markdown sections, separated by blank lines, with at most `$limit` errors and `$limit` findings.
def summary($repo; $root; $limit):
  (.fail_on // "never") as $fail_on
  | [
      "## async-vet",
      if .status == "passed" then "**Passed** (`--fail-on \($fail_on)`)"
      elif .status == "violations" then "**Failed**: findings violate `--fail-on \($fail_on)`"
      elif .complete then "**Error**"
      else "**Error**: the check is incomplete, so its findings can't be trusted"
      end,
      if .summary.units > 0 or .complete then
        "Analyzed \(.summary.units) unit(s) in \(.summary.packages) package(s): "
        + if .summary.findings == 0 then "no findings"
          else "\(.summary.findings) finding(s) ("
            + (.summary.by_rule | to_entries | map("`\(.key)`: \(.value)") | join(", ")) + ")"
          end
      else empty
      end,
      (.errors | select(length > 0) | .[:$limit] | map("- \(.kind): \(.message | code(500))") | join("\n")),
      (.errors | length - $limit | select(. > 0) | "\(.) more errors are in the step's log."),
      (.findings | select(length > 0) | [
        "| Rule | Location | Async context | Operation | Call chain |",
        "| --- | --- | --- | --- | --- |",
        (.[:$limit][]
          | (if .caller then (.caller.file | repo_path($repo; $root)) // .caller.file else null end) as $file
          | "| \(.rule | code(200)) | \(if $file then "\($file):\(.caller.start[0])" | code(200) else "" end) "
            + "| \(.async_context | code(200)) | \(.operation.name | code(200)) | \(.chain | join(" -> ") | code(200)) |")
      ] | join("\n")),
      (.findings | length - $limit | select(. > 0) | "\(.) more findings are in the step's log.")
    ]
  | join("\n\n") + "\n";
