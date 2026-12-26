# The first thing that runs in the sandbox: checks out each project, then runs
# the command. Arguments: the command, then the projects' folders, whose Git
# data is in /git/0, /git/1 and so on.

check_out() {
    if [ ! -d "$data/objects" ]; then
        echo "Its Git data is elsewhere, as for a linked worktree or a submodule."
        return 1
    elif [ -e "$data/objects/info/alternates" ]; then
        echo "It takes objects from another repository."
        return 1
    elif [ ! -d "$data/refs/heads" ]; then
        echo "It keeps its branches in the reftable format."
        return 1
    fi
    # All but the objects are few, and Git writes to them.
    mkdir -p "$project" && cd "$project" &&
        git init --quiet --template= &&
        echo "$data/objects" >.git/objects/info/alternates &&
        cp -r "$data"/[!o]* .git/ || return
    if ! git rev-parse --quiet --verify HEAD >/dev/null; then
        echo "It has no commit yet, or is a SHA-256 repository."
        return 1
    fi
    git -c checkout.workers=8 -c checkout.thresholdForParallelism=100 \
        reset --quiet --hard HEAD
}

command=$1
shift
number=0
for project; do
    data=/git/$number
    number=$((number + 1))
    why=$(check_out 2>&1) && continue
    # Rather than a part of it, which would look like all.
    rm -rf "$project"
    echo "$project is not here, as it could not be checked out. $why" >&2
done
exec bash -c "$command"
