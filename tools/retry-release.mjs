import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const maxRetries = 5;
const missingRunner =
  "The job was not acquired by Runner of type hosted even after multiple attempts";

export function retryRelease(run, api) {
  const { id, run_attempt: attempt } = run;
  if (
    run.event !== "workflow_dispatch" ||
    run.head_branch !== "main" ||
    run.conclusion !== "failure" ||
    !Number.isSafeInteger(id) ||
    !Number.isInteger(attempt) ||
    attempt < 1 ||
    attempt > maxRetries
  )
    return "No eligible release attempt.";

  const { jobs } = api(`actions/runs/${id}/attempts/${attempt}/jobs`);
  const mac = jobs.find(
    (job) => job.name === "package (macos-15, talkin-macos-arm64)",
  );
  const completed = (name, result) =>
    jobs.some((job) => job.name === name && job.conclusion === result);
  if (
    jobs.length !== 4 ||
    !completed("plan", "success") ||
    !completed("package (windows-2022, talkin-win-x64)", "success") ||
    !completed("publish", "skipped") ||
    mac?.conclusion !== "cancelled" ||
    !Number.isSafeInteger(mac.id) ||
    mac.runner_id !== 0 ||
    mac.runner_name ||
    mac.steps?.length !== 0
  )
    return "The Mac was not the only job blocked before startup.";

  const check = mac.check_run_url?.match(/\/check-runs\/(\d+)$/)?.[1];
  if (
    !check ||
    !api(`check-runs/${check}/annotations`).some(
      (note) =>
        note.annotation_level === "failure" && note.message === missingRunner,
    )
  )
    return "No hosted runner acquisition error.";

  // Avoid reviving an old release or processing the same completion twice.
  const [latest] = api(
    "actions/workflows/release.yml/runs?branch=main&event=workflow_dispatch&per_page=1",
  ).workflow_runs;
  if (
    latest?.id !== id ||
    latest.run_attempt !== attempt ||
    latest.status !== "completed" ||
    latest.conclusion !== "failure"
  )
    return "The release has already advanced.";

  api(`actions/jobs/${mac.id}/rerun`, "POST");
  return `Requested macOS retry ${attempt} of ${maxRetries} for release run ${id}.`;
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  const event = JSON.parse(readFileSync(process.env.GITHUB_EVENT_PATH, "utf8"));
  const api = (path, method = "GET") => {
    const output = execFileSync(
      "gh",
      [
        "api",
        "--method",
        method,
        `repos/${process.env.GITHUB_REPOSITORY}/${path}`,
      ],
      { encoding: "utf8" },
    );
    if (method === "GET") return JSON.parse(output);
  };
  console.log(retryRelease(event.workflow_run, api));
}
