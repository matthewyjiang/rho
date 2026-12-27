# The first thing that runs in the sandbox: checks out each project, then runs
# the command. Arguments: the command, then the projects' folders on the host,
# where only their Git data is.

# Runs in a shell of its own, so nothing it sets reaches the command.
check_out() {
    # Or Git would take a project around this one for it, if it can't read this.
    export GIT_DIR=.git
    # What a project's data has to be, whatever this Git starts new ones with.
    export GIT_DEFAULT_HASH=sha1 GIT_DEFAULT_REF_FORMAT=files
    if [ ! -f "$data/HEAD" ] || [ ! -d "$data/objects" ]; then
        echo "Its Git data is elsewhere, as for a linked worktree or a submodule, or has links in it."
        return 1
    elif [ -e "$data/objects/info/alternates" ]; then
        echo "It takes objects from another repository."
        return 1
    elif [ ! -d "$data/refs/heads" ]; then
        echo "It keeps its branches in the reftable format."
        return 1
    fi
    # All but the objects is copied: it is small, and Git writes to it.
    mkdir "./$name" && cd "./$name" && git init --quiet --template= &&
        echo "$data/objects" >.git/objects/info/alternates || return
    for part in HEAD packed-refs refs shallow; do
        [ ! -e "$data/$part" ] || cp -R "$data/$part" .git/ || return
    done
    # `refs` is as the host has it now, but on Linux this file as it was at the
    # start. If Git replaced it since, a branch could be missing or an old one.
    if [ "$(stat -c %h "$data/packed-refs" 2>/dev/null)" = 0 ]; then
        echo "Its branches changed meanwhile. Try again."
        return 1
    fi
    if ! git rev-parse --quiet --verify HEAD >/dev/null; then
        echo "It has no commit yet, a HEAD that Git cannot read, or is a SHA-256 repository."
        return 1
    fi
    git -c checkout.workers=8 -c checkout.thresholdForParallelism=100 \
        reset --quiet --hard
}

# Git is one of Apple's developer tools, and macOS's /usr/bin/git only looks
# for it, with complaints.
tools=$(xcode-select -p 2>/dev/null) && PATH=$tools/usr/bin:$PATH

command=$1
shift
# Or a project from `/tmp` could already have its Git data here.
cd "$(mktemp -d)" || exit
# Also the names of those that failed, or another project would pass for one.
taken=/
for project; do
    data=$project/.git
    name=${project##*/}
    while [ -e "./$name" ] || [[ $taken == *"/$name/"* ]]; do name=$name-2; done
    taken+=$name/
    why=$(check_out 2>&1) && continue
    # Rather than a part of it, which would look like all.
    rm -rf "./$name"
    echo "$project is not here, as it could not be checked out. ${why:0:500}" >&2
done
exec bash -c "$command"
