//! Those of `proto/git_operations.proto`.

use jolt_git::{Checkout, Error, MovedBranch, Overwritten, RebaseAction, RebaseEntry, ResetMode, Rewritten, UpdateFailure};

use super::{Field, NOT_KNOWN, Unknown, read};
use crate::messages::{
    AbortGitOperation, CherryPickGitCommits, GitAppliedCommits, GitLocalChanges, GitMerge, GitMergeOption, GitMerged, GitOperation,
    GitOperationDone, GitRange, GitRebase, GitRebaseOption, GitRebaseOutcome, GitRebaseStart, GitRebaseStep, GitRemoteBranch,
    GitStashedChanges, GitUpdate, GitUpdateMethod, GitUpdateOutcome, MergeInGit, RebaseGit, RevertGitCommits, RunGitOperation,
    UpdateFromGit,
};
use crate::wire;

messages! {
    RunGitOperation = RunGitOperation { folder, operation, local_changes }
    UpdateFromGit = UpdateFromGit { folder, method, tags, upstream, saved_as }
    MergeInGit = MergeInGit { folder, merged, options }
    RebaseGit = RebaseGit { folder, step }
    AbortGitOperation = AbortGitOperation { folder, state }
    CherryPickGitCommits = CherryPickGitCommits { folder, commits, mark_published }
    RevertGitCommits = RevertGitCommits { folder, commits }
}

wrapped! {
    GitOperationDone = RunGitOperationAnswer { done }
    GitUpdate = UpdateFromGitAnswer { update }
    GitMerge = MergeInGitAnswer { merge }
    GitRebase = RebaseGitAnswer { rebase }
    GitAppliedCommits = CherryPickGitCommitsAnswer { applied }
    GitAppliedCommits = RevertGitCommitsAnswer { applied }
}

results! {
    GitStashedChanges = AbortGitOperationAnswer { stashed }
}

choices! {
    GitOperation = GitOperation in git_operation {
        CheckOut { target, is_shared } as GitCheckout,
        Merge(branch),
        Reset { mode, commit } as GitReset,
    }
    Checkout = GitCheckoutTarget in git_checkout_target {
        Reference(name),
        Detached(name),
        NewBranch { name, start, reset } as GitNewBranch,
    }
    GitLocalChanges = GitLocalChanges in git_local_changes {
        Keep,
        Overwrite,
        Stash { message, with_index } as GitStashedMeanwhile,
    }
    GitStashedChanges = GitStashedChanges in git_stashed_changes {
        None,
        Restored,
        NotRestored(failure),
        Kept,
        NotStashed(error),
    }
    UpdateFailure = GitFailure in git_failure {
        Conflicts,
        LocalChangesOverwritten(files),
        UntrackedOverwritten(files),
        Unmerged,
        InUse { branch, folder, message } as GitCheckedOutElsewhere,
        Error(error),
    }
    GitUpdateOutcome = GitUpdateOutcome in git_update_outcome {
        NotNeeded,
        Updated,
        Rebasing,
        HasConflicts,
        NoCurrentBranch,
        NoTrackedBranch(branch),
        NotFetched(error),
        Failed(failure),
    }
    GitMerged = GitMerged in git_merged {
        Revision(name),
        Pull(branch),
    }
    GitMergeOption = GitMergeOption in git_merge_option {
        NoFastForward,
        FastForwardOnly,
        Squash,
        NoCommit,
        NoVerify,
        AllowUnrelatedHistories,
        Message(text),
    }
    GitRebaseStep = GitRebaseStep in git_rebase_step {
        Start(start),
        Edit { base, entries } as GitRebaseEdit,
        Continue,
        Skip,
    }
    RebaseAction = GitRebaseAction in git_rebase_action {
        Pick,
        Reword(message),
        Edit,
        Fixup,
        Drop,
        UpdateRef,
    }
    GitRebaseOutcome = GitRebaseOutcome in git_rebase_outcome {
        Done,
        StoppedToEdit,
        Conflicts,
        Failed(error),
        ChangesNotRestored,
    }
}

/// Its failure, if there was one.
impl Field<Option<wire::GitFailure>> for Result<(), UpdateFailure> {
    fn into_wire(self) -> Option<wire::GitFailure> {
        self.err().map(Field::into_wire)
    }

    fn from_wire(wire: Option<wire::GitFailure>) -> Result<Self, Unknown> {
        Ok(wire.map(UpdateFailure::from_wire).transpose()?.map_or(Ok(()), Err))
    }
}

messages! {
    GitOperationDone = GitOperationDone { failure, stashed }
    Overwritten = GitOverwritten { files, message }
    GitRemoteBranch = GitRemoteBranch { remote, branch }
    GitUpdate = GitUpdate { outcome, stashed, range }
    GitRange = GitRange { start, end }
    GitMerge = GitMerge { failure, range }
    GitRebaseStart = GitRebaseStart { upstream, onto, branch, options }
    RebaseEntry = GitRebaseEntry { commit, action }
    GitRebase = GitRebase { outcome, has_stashed, is_under_way, branch, rewritten }
    GitAppliedCommits = GitAppliedCommits { applied, failure }
    Rewritten = GitRewritten { old_head, new_head, first_new, commits, branches }
    MovedBranch = GitMovedBranch { name, from, to }
}

values! {
    ResetMode = GitResetMode {
        Soft = Soft,
        Mixed = Mixed,
        Hard = Hard,
        Keep = Keep,
    }
    GitUpdateMethod = GitUpdateMethod {
        Merge = Merge,
        Rebase = Rebase,
        Reset = Reset,
    }
    GitRebaseOption = GitRebaseOption {
        RebaseMerges = RebaseMerges,
        KeepEmpty = KeepEmpty,
        UpdateRefs = UpdateRefs,
        Autosquash = Autosquash,
        NoAutosquash = NoAutosquash,
    }
}
