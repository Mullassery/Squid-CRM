-- Invitations to a workspace. Only the token's SHA-256 is stored; the link is
-- shown once to whoever made it.
CREATE TABLE IF NOT EXISTS core.workspace_invitations (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id UUID NOT NULL REFERENCES core.workspaces(id) ON DELETE CASCADE,
    email        TEXT NOT NULL,
    role_id      UUID NOT NULL REFERENCES core.roles(id) ON DELETE CASCADE,
    token_hash   TEXT NOT NULL UNIQUE,
    invited_by   UUID REFERENCES core.users(id) ON DELETE SET NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at   TIMESTAMPTZ NOT NULL,
    accepted_at  TIMESTAMPTZ
);

-- One open invitation per address; inviting again replaces it.
CREATE UNIQUE INDEX IF NOT EXISTS workspace_invitations_open_idx
    ON core.workspace_invitations (workspace_id, lower(email)) WHERE accepted_at IS NULL;
