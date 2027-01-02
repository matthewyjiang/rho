extension(
    name = "Gitea and Codeberg",
    version = "0.1.0",
    api = "experimental-1",
    description = "Show pull requests from Codeberg, Gitea and Forgejo",
    runs = ["tea"],
    git_hosts = {
        "codeberg.org": {"name": "Forgejo", "page": "/{owner}/{repo}/pulls/{number}"},
        "gitea.com": {"name": "Gitea", "page": "/{owner}/{repo}/pulls/{number}"},
        "*": {"name": "Gitea", "page": "/{owner}/{repo}/pulls/{number}"},
    },
)

def logins():
    listed = run(["tea", "login", "list", "--output", "json"])
    if listed.code != 0:
        failed("Couldn't list tea accounts. Check `tea login list` where Rho runs.")
    return json.decode(listed.out)

# The host in a server's address, without its port and folder.
def host_of(url):
    return url.split("://")[-1].split("/")[0].split(":")[0].lower()

# Is tea signed in to this server? Its own list says so, without asking the server.
def signed_in(host):
    return any([host_of(l["url"]) == host for l in logins()])

# tea has one saved login per server. Name it, so that its default can't answer.
def login(host):
    saved = logins()
    names = [l["name"] for l in saved if host_of(l["url"]) == host]
    if not names:
        signed_out("Run `tea login add` for https://%s where Rho runs." % host)
    same = [l for l in saved if l["name"].lower() == names[0].lower()]
    if len(names) > 1 or len(same) > 1 or not names[0].strip() or names[0].startswith("-"):
        failed("More than one tea login matches %s. Check `tea login list`." % host)
    return names[0]

def get(host, path):
    answer = run(["tea", "api", "--login", login(host), "--method", "GET", "--include", path])
    # tea exits 0 on an HTTP error too. --include puts "HTTP/2.0 404 Not Found" on stderr.
    status = answer.err.split("\n")[0].split(" ")
    if answer.code != 0 or len(status) < 2 or not status[0].startswith("HTTP/"):
        failed("Couldn't reach %s with tea. Check `tea login list` where Rho runs." % host)
    if status[1] == "401":
        signed_out("Run `tea login add` for https://%s where Rho runs." % host)
    if status[1] == "404":
        not_found("Couldn't find that repository or pull request on %s, or your account can't access it." % host)
    if status[1] != "200":
        failed("%s returned HTTP %s." % (host, status[1]))
    return json.decode(answer.out)

def pulls(repo):
    return "/repos/%s/%s/pulls" % (quote(repo["owner"]), quote(repo["name"]))

def describe_pull(repo, pull):
    state = "merged" if pull["merged"] else pull["state"]
    if state == "open" and pull.get("draft"):
        state = "draft"
    return {
        "repo": repo,
        "number": pull["number"],
        "title": pull["title"],
        "url": pull["html_url"],
        "state": state,
        "head_oid": pull["head"].get("sha") or None,
        "updated_at": pull["updated_at"],
        "opened_at": pull["created_at"],
        "merged_at": pull.get("merged_at"),
        "author": (pull.get("user") or {}).get("login"),
        "head": pull["head"]["ref"],
        "base": pull["base"]["ref"],
        "body": pull.get("body") or "",
        "additions": pull.get("additions"),
        "deletions": pull.get("deletions"),
        "changed_files": pull.get("changed_files"),
        "merge_commit": pull.get("merge_commit_sha") or None,
    }

def detail(ask):
    pull = get(ask["host"], "%s/%d" % (pulls(ask["repo"]), ask["number"]))
    return describe_pull(ask["repo"], pull)

summary = detail

def branch(ask):
    for state in ["open", "closed"]:
        for page in [1, 2]:
            # Newest first. Forgejo filters by head, Gitea ignores it.
            found = get(ask["host"], "%s?state=%s&head=%s&limit=50&page=%d" % (
                pulls(ask["repo"]), state, quote(ask["branch"]), page))
            for pull in found:
                head, base = pull["head"], pull["base"]
                # The default branch has no pull request of its own. Not every clone knows which it is.
                if (base.get("repo") or {}).get("default_branch") == ask["branch"]:
                    return None
                # Not a fork's branch of the same name. A deleted fork has id 0.
                if head["ref"] == ask["branch"] and head.get("repo_id") and head["repo_id"] == base.get("repo_id"):
                    return describe_pull(ask["repo"], pull)
            if len(found) < 50:
                break
            if page == 2:
                failed("Checked the 100 newest %s pull requests without finding this branch. Link the pull request by URL instead." % state)
    return None

def status(ask):
    return {"accounts": [{"login": get(ask["host"], "/user")["login"]}]}
