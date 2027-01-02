extension(
    name = "GitCafe",
    version = "0.1.0",
    api = "experimental-1",
    description = "Show pull requests from git.cafe",
    runs = ["cafe"],
    git_hosts = {
        "git.cafe": {"name": "GitCafe", "page": "/{owner}/{repo}/pull/{number}"},
    },
)

def get(path):
    answer = run(["cafe", "api", path, "--host", "https://git.cafe/api", "--no-input", "--no-update-check"])
    if answer.code == 3:
        signed_out("Run `cafe auth login` where Rho runs.")
    if answer.code == 5:
        not_found("Couldn't find that repository or pull request on GitCafe, or your account can't access it.")
    if answer.code != 0:
        failed("`cafe` request failed. Check your connection or run `cafe auth login` where Rho runs.")
    return json.decode(answer.out)

def pulls(repo):
    return "/repos/%s/%s/pulls" % (quote(repo["owner"]), quote(repo["name"]))

def describe_pull(repo, pull):
    return {
        "repo": repo,
        "number": pull["number"],
        "title": pull["title"],
        "url": "https://git.cafe/%s/%s/pull/%d" % (repo["owner"], repo["name"], pull["number"]),
        "state": "draft" if pull["state"] == "open" and pull["draft"] else pull["state"],
        "head_oid": pull.get("headOid") or None,
        "updated_at": pull["updatedAt"],
        "opened_at": pull["createdAt"],
        "merged_at": pull.get("mergedAt"),
        "author": (pull.get("author") or {}).get("login"),
        "head": pull["sourceBranch"],
        "base": pull["targetBranch"],
        "body": pull.get("description") or "",
        "additions": pull.get("additions"),
        "deletions": pull.get("deletions"),
        "changed_files": pull.get("changedFiles"),
        "merge_commit": pull.get("mergeResultOid") or None,
    }

def detail(ask):
    return describe_pull(ask["repo"], get("%s/%d" % (pulls(ask["repo"]), ask["number"])))

summary = detail

def branch(ask):
    # The list doesn't say which repository a branch is in, so GitCafe leaves out forks.
    newest = "%s?sourceBranches=%s&crossForkValues=%s&sort=newest&limit=1" % (
        pulls(ask["repo"]), quote(json.encode([ask["branch"]])), quote("[false]"))
    for query in [newest + "&state=open", newest]:
        for pull in get(query)["items"]:
            if pull["sourceBranch"] != ask["branch"]:
                failed("`cafe` returned a pull request for a different branch.")
            return describe_pull(ask["repo"], pull)
    return None

def status(_ask):
    account = get("/auth/principal")
    return {"accounts": [{"login": account.get("login") or account["handle"]}]}
