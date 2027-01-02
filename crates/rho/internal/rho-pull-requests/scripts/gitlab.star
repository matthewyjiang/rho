extension(
    name = "GitLab",
    version = "0.1.0",
    api = "experimental-1",
    description = "Show merge requests from GitLab",
    runs = ["glab"],
    env = ["GITLAB_TOKEN", "GITLAB_ACCESS_TOKEN", "OAUTH_TOKEN", "GLAB_CONFIG_DIR"],
    git_hosts = {
        "gitlab.com": {
            "name": "GitLab",
            "page": "/{owner}/{repo}/-/merge_requests/{number}",
            "actions": ["comment", "draft", "ready", "merge"],
        },
        "*": {
            "name": "GitLab",
            "page": "/{owner}/{repo}/-/merge_requests/{number}",
            "actions": ["comment", "draft", "ready", "merge"],
        },
    },
)

# Is glab signed in to this server? Its settings say so, without asking the server.
def signed_in(host):
    def token(of):
        return run(["glab", "config", "get", "token", "--host", of]).out.strip()
    # A token from the environment counts for every server, so it says nothing about this one.
    return token(host) not in ["", token("none.invalid")]

# Asks the GitLab API. Gives the HTTP status, the answer if that is a success, and the next page's number.
def ask_api(host, path, method = "GET", body = None):
    command = ["glab", "api", path, "--hostname", host, "--method", method, "--include"]
    if body == None:
        answer = run(command)
    else:
        answer = run(command + ["--input", "-"], stdin = json.encode(body))
    head, _, text = answer.out.replace("\r\n", "\n").partition("\n\n")
    lines = head.split("\n")
    status = lines[0].split(" ")
    if not status[0].startswith("HTTP/") or len(status) < 2:
        failed("glab returned no HTTP status. Check `glab auth status --hostname %s` where Rho runs." % host)
    if status[1] == "401":
        signed_out("Run `glab auth login --hostname %s` where Rho runs." % host)
    if answer.code != 0 or not status[1].startswith("2"):
        return status[1], None, ""
    following = [line.partition(":")[2].strip() for line in lines if line.lower().startswith("x-next-page:")]
    return status[1], json.decode(text), following[0] if following else ""

# The answer and the next page's number, or None when GitLab has no such thing.
def call(host, path, method = "GET", body = None):
    status, answer, following = ask_api(host, path, method, body)
    if status == "404":
        return None
    # Headers and error bodies can hold secrets, so only the status is shown.
    if answer == None:
        failed("GitLab returned HTTP %s." % status)
    return answer, following

# For what a merge request can be shown without: None when GitLab doesn't give it.
def extra(host, path):
    return ask_api(host, path)[1]

def get(host, path):
    answer = call(host, path)
    if answer == None:
        not_found("Couldn't find that project or merge request on GitLab, or your account can't access it.")
    return answer[0]

def status(ask):
    return {"accounts": [{"login": get(ask["host"], "user")["username"]}]}

def project(ask):
    return "projects/" + quote("%s/%s" % (ask["repo"]["owner"], ask["repo"]["name"]))

def request(ask):
    return "%s/merge_requests/%d" % (project(ask), ask["number"])

# How a pipeline stands: for all checks together, and as one check.
PIPELINES = {
    "success": ("passing", "passed"),
    "failed": ("failing", "failed"),
    "canceled": ("failing", "cancelled"),
    "running": ("pending", "running"),
    "created": ("pending", "pending"),
    "waiting_for_resource": ("pending", "pending"),
    "preparing": ("pending", "pending"),
    "pending": ("pending", "pending"),
    "manual": ("pending", "pending"),
    "scheduled": ("pending", "pending"),
}

# The pipeline of the newest commit. One of an earlier commit says nothing about this one.
def head_pipeline(mr):
    pipeline = mr.get("head_pipeline")
    if pipeline and pipeline["sha"] and pipeline["sha"] == mr.get("sha") and pipeline["status"] in PIPELINES:
        return pipeline
    return None

def describe(ask, mr):
    state = {"opened": "open", "locked": "open"}.get(mr["state"], mr["state"])
    if state == "open" and mr["draft"]:
        state = "draft"
    if state in ["open", "draft"] and not mr.get("sha"):
        failed("This merge request has no commits yet.")
    status = mr.get("detailed_merge_status")
    pipeline = head_pipeline(mr)
    mergeable = {"checking": "undetermined", "unchecked": "undetermined", "preparing": "undetermined"}
    if state in ["open", "draft"]:
        mergeable.update({"mergeable": "clean", "conflict": "conflicting"})
    return {
        "repo": ask["repo"],
        "number": ask["number"],
        "title": mr["title"],
        "url": mr["web_url"],
        "state": state,
        "head_oid": mr.get("sha") or None,
        "rollup": PIPELINES[pipeline["status"]][0] if pipeline else None,
        "updated_at": mr["updated_at"],
        "opened_at": mr["created_at"],
        "merged_at": mr.get("merged_at"),
        "mergeable": mergeable.get(status),
        "review": {"not_approved": "required", "requested_changes": "changes_requested"}.get(status),
    }

def summary(ask):
    return describe(ask, get(ask["host"], request(ask)))

def branch(ask):
    # The default branch has no merge request of its own. Not every clone knows which it is.
    if get(ask["host"], project(ask)).get("default_branch") == ask["branch"]:
        return None
    found = get(ask["host"], "%s/merge_requests?scope=all&state=all&source_branch=%s&order_by=created_at&sort=desc&per_page=100" % (
        project(ask), quote(ask["branch"])))
    # Not a fork's branch of the same name. An open one first, then the newest.
    own = [mr for mr in found if mr.get("source_project_id") == mr["project_id"]]
    if not own:
        if len(found) == 100:
            failed("The 100 newest merge requests from a branch of this name are all from forks. Link the merge request by URL instead.")
        return None
    opened = [mr for mr in own if mr["state"] == "opened"]
    return summary({"host": ask["host"], "repo": ask["repo"], "number": (opened or own)[0]["iid"]})

def detail(ask):
    host = ask["host"]
    mr = get(host, request(ask))
    said = describe(ask, mr)
    methods = []
    if said["state"] == "open" and said["mergeable"] == "clean":
        settings = extra(host, project(ask))
        if settings and plain_merge(mr, settings):
            methods = ["merge"]
    count = mr.get("changes_count") or ""
    said.update({
        "author": mr["author"]["username"],
        "head": mr["source_branch"],
        "base": mr["target_branch"],
        "body": mr.get("description") or "",
        # "1000+" when there are more than GitLab counts.
        "changed_files": int(count) if count.isdigit() else None,
        "merge_methods": methods,
        # Empty when GitLab doesn't say, so that Rho's own comments aren't taken for news.
        "viewer": (extra(host, "user") or {}).get("username", ""),
        "merged_by": (mr.get("merge_user") or {}).get("username"),
        "merge_commit": mr.get("merge_commit_sha") or None,
    })
    said.update(checks(host, mr))
    said.update(discussions(ask, mr))
    return said

WAITING = ["running", "pending"]
BROKEN = ["failed", "cancelled"]

def checks(host, mr):
    head = head_pipeline(mr)
    if not head:
        return {}
    status = PIPELINES[head["status"]][1]
    whole = {"name": "GitLab pipeline", "status": status, "url": head.get("web_url")}
    if not head.get("id") or not head.get("project_id"):
        return {"checks": [whole]}
    _, jobs, following = ask_api(host, "projects/%d/pipelines/%d/jobs?per_page=100" % (head["project_id"], head["id"]))
    if jobs == None:
        # Not read, so never all passed.
        return {"checks": [whole], "checks_total": 2}
    found = [check for check in [job_check(job, head) for job in jobs] if check]
    # Count what wasn't read too, so that the checks never all pass without it.
    total = len(jobs) + (1 if following else 0)
    # Jobs that start other pipelines aren't listed. Green jobs don't pass one that waits or failed.
    if status in WAITING:
        shown = any([check["status"] in WAITING for check in found])
    elif status in BROKEN:
        shown = any([check["status"] in BROKEN for check in found])
    else:
        shown = total > 0
    if not shown:
        found.append(whole)
        total += 1
    if not found:
        return {"checks": [whole], "checks_total": total + 1}
    return {"checks": found, "checks_total": total}

def job_check(job, head):
    # The pipeline may have moved on since the merge request was read.
    if any([job["pipeline"].get(key) != head.get(key) for key in ["id", "project_id", "sha", "status"]]):
        return None
    allowed = job["allow_failure"]
    status = job["status"]
    if status in ["failed", "canceled"] and allowed:
        said = "neutral"
    elif status in ["failed", "canceled"] and head["status"] == "success":
        return None
    elif status == "skipped" or (status == "manual" and allowed):
        said = "skipped"
    elif status == "canceling":
        said = "running"
    elif status in PIPELINES:
        said = PIPELINES[status][1]
    else:
        return None
    return {
        "name": job["name"],
        "workflow": job.get("stage"),
        "status": said,
        "url": job.get("web_url"),
        "required": False if allowed else None,
    }

def discussions(ask, mr):
    count = mr["user_notes_count"]
    if count == 0:
        return {}
    threads, comments, seen = [], [], {}
    # GitLab hides notes after it makes the pages, so a short page may have a next one.
    for page in range(1, 1000):
        answer = call(ask["host"], "%s/discussions?per_page=100&page=%d" % (request(ask), page))
        if answer == None:
            failed("Couldn't read discussions from GitLab. Check your access to the merge request.")
        rows, following = answer
        for discussion in rows:
            notes = [note for note in discussion["notes"] if not note["system"]]
            for note in notes:
                if note["id"] in seen:
                    failed("GitLab repeated notes from one page to the next. Refresh the merge request.")
                seen[note["id"]] = True
            if notes and notes[0].get("position"):
                threads.append(thread(discussion["id"], notes, mr))
            else:
                comments.extend(notes)
        if not following:
            break
        if following != str(page + 1):
            failed("GitLab returned inconsistent discussion pages. Refresh the merge request.")
    if len(seen) < count:
        failed("GitLab returned only %d of %d notes. Refresh the merge request, or check its discussions on GitLab." % (len(seen), count))
    comments = sorted(comments, key = lambda note: (note["created_at"], note["id"]))
    return {"posts": [post(note, mr) for note in comments], "threads": threads}

def post(note, mr):
    return {
        "id": str(note["id"]),
        "at": note["created_at"],
        "author": note["author"]["username"],
        "avatar_url": note["author"].get("avatar_url"),
        "body": note["body"],
        "url": "%s#note_%d" % (mr["web_url"], note["id"]),
        "internal": note.get("internal"),
    }

def thread(id, notes, mr):
    at = notes[0]["position"]
    if at.get("new_line"):
        path, line, side = at.get("new_path"), at["new_line"], "new"
    elif at.get("old_line"):
        path, line, side = at.get("old_path"), at["old_line"], "old"
    else:
        path, line, side = at.get("new_path") or at.get("old_path"), None, None
    if not path:
        failed("GitLab returned a review comment without a file path. Open the discussion on GitLab.")
    # A later open reply reopens a resolved thread.
    if notes[0].get("resolved") and not any([note.get("resolved") == False for note in notes]):
        state = "resolved"
    elif at.get("head_sha") and mr.get("sha") and at["head_sha"] != mr["sha"]:
        state = "outdated"
    else:
        state = "open"
    return {"id": id, "path": path, "line": line, "side": side, "state": state, "comments": [post(note, mr) for note in notes]}

def diff(ask):
    mr = get(ask["host"], request(ask) + "/changes?unidiff=true")
    if not mr["sha"] or (mr.get("diff_refs") or {}).get("head_sha", mr["sha"]) != mr["sha"]:
        failed("The merge request changed while loading the diff. Try again.")
    changes = mr["changes"]
    # GitLab can cap even the count ("1000+"). A part of the list must never pass for all of it.
    count = mr.get("changes_count") or ""
    files = int(count) if count.isdigit() else len(changes)
    if files < len(changes) or (mr["overflow"] and files == len(changes)):
        failed("GitLab didn't return a complete file count. Open the diff on GitLab.")
    patch, left_out = [], []
    for change in changes:
        text = change.get("diff") or ""
        if change.get("collapsed") or change.get("too_large") or not text:
            left_out.append({"path": change["new_path"], "additions": 0, "deletions": 0, "why": "no_text"})
            continue
        if text.startswith("--- "):
            text = "diff --git %s %s\n%s" % (git_path("a/" + change["old_path"]), git_path("b/" + change["new_path"]), text)
        elif not text.startswith("diff --git "):
            failed("GitLab didn't return a unified diff.")
        patch.append(text if text.endswith("\n") else text + "\n")
    return {"head_oid": mr["sha"], "files": files, "patch": "".join(patch), "left_out": left_out}

# A path as git writes it in a patch.
def git_path(path):
    quoted = path.replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n").replace("\t", "\\t")
    return path if quoted == path else '"%s"' % quoted

def act(ask):
    action = ask["action"]
    if action["kind"] == "comment":
        # GitLab runs a line such as /merge in a comment.
        if any([line.strip().startswith("/") for line in action["body"].replace("\r", "\n").split("\n")]):
            failed("Quote lines starting with / so GitLab doesn't run them as quick actions.")
        write(ask, "/notes", "POST", {"body": action["body"]})
    elif action["kind"] == "merge":
        merge(ask, action)
    else:
        set_draft(ask, action["kind"] == "draft")
    return {}

def write(ask, path, method, body):
    answer = call(ask["host"], request(ask) + path, method, body)
    if answer == None:
        not_found("GitLab couldn't find the merge request.")
    return answer[0]

# GitLab changes the title itself. Writing the title could undo someone else's edit.
def set_draft(ask, draft):
    number = str(ask["number"])
    said = call(ask["host"], "graphql", "POST", {
        "query": "mutation SetDraft($input: MergeRequestSetDraftInput!) { mergeRequestSetDraft(input: $input) { errors mergeRequest { iid draft } } }",
        "variables": {"input": {
            "projectPath": "%s/%s" % (ask["repo"]["owner"], ask["repo"]["name"]),
            "iid": number,
            "draft": draft,
        }},
    })
    answer = said[0] if said else {}
    payload = (answer.get("data") or {}).get("mergeRequestSetDraft") or {}
    if answer.get("errors") or payload.get("errors") != [] or payload["mergeRequest"] != {"iid": number, "draft": draft}:
        failed("GitLab didn't confirm the draft change. Refresh the merge request.")

# Whether GitLab makes a merge commit that keeps the branch and its commits. A
# setting that GitLab doesn't name could be any, but its flags for deleting the
# branch are null when nobody set them.
def plain_merge(mr, settings):
    return (
        settings.get("merge_method") == "merge" and
        settings.get("remove_source_branch_after_merge") == False and
        settings.get("squash_option") in ["never", "default_off", "default_on"] and
        mr.get("squash") == False and
        mr.get("squash_on_merge") == False and
        mr.get("merge_when_pipeline_succeeds") == False and
        mr.get("should_remove_source_branch", True) in [None, False] and
        mr.get("force_remove_source_branch", True) in [None, False]
    )

def merge(ask, action):
    if action["method"] != "merge":
        failed("Rho only supports plain merge commits on GitLab.")
    # GitLab checks the commit again as it merges, but not the project's settings.
    mr = get(ask["host"], request(ask))
    if mr["state"] != "opened" or mr["draft"] or mr["detailed_merge_status"] != "mergeable" or mr["sha"] != action["head_oid"]:
        failed("The merge request changed or can't be merged right now. Refresh and try again.")
    if not plain_merge(mr, get(ask["host"], project(ask))):
        failed("Rho can't confirm a plain merge commit without squash, auto-merge or deleting the branch. Check the settings on GitLab.")
    said = write(ask, "/merge", "PUT", {"sha": action["head_oid"], "should_remove_source_branch": False, "squash": False})
    if said["state"] != "merged" or said["sha"] != action["head_oid"]:
        failed("GitLab didn't confirm the merge. Check the merge request before you try again.")
