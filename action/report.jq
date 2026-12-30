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

# Errors of the check first, then findings, at most `$max` of each annotation type.
def annotations($repo; $root; $max):
  [.findings[] | select(.level == "error")] as $denied
  | [.findings[] | select(.level != "error")] as $warned
  | ([$max - (.errors | length), 0] | max) as $room
  | (.errors[:$max][] | annotation("error"; ["title=" + ("async-vet (\(.kind))" | command_property)]; .message)),
    ($denied[:$room][] | finding_annotation($repo; $root)),
    ($warned[:$max][] | finding_annotation($repo; $root)),
    ((.errors | length) + (.findings | length)
      - ([.errors | length, $max] | min) - ([$denied | length, $room] | min) - ([$warned | length, $max] | min)
      | select(. > 0)
      | annotation("notice"; ["title=async-vet"]; "\(.) more errors and findings aren't annotated; the step's log shows them all"));

def cell: gsub("\\|"; "\\|") | gsub("[\r\n]+"; " ");
def code: "`" + (cell | gsub("`"; "'")) + "`";

# Markdown sections, separated by blank lines.
def summary($repo; $root; $max):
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
      (.errors | select(length > 0) | map("- \(.kind): \(.message | cell)") | join("\n")),
      (.findings | select(length > 0) | [
        "| Rule | Location | Async context | Operation | Call chain |",
        "| --- | --- | --- | --- | --- |",
        (.[:$max][]
          | (if .caller then (.caller.file | repo_path($repo; $root)) // .caller.file else null end) as $file
          | "| \(.rule | code) | \(if $file then "\($file):\(.caller.start[0])" | code else "" end) "
            + "| \(.async_context | code) | \(.operation.name | code) | \(.chain | join(" -> ") | code) |")
      ] | join("\n")),
      (.findings | length - $max | select(. > 0) | "\(.) more findings are in the step's log.")
    ]
  | join("\n\n") + "\n";
