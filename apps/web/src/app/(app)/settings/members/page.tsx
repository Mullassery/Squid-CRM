"use client";

import { useState } from "react";
import { api } from "@/lib/api";
import { gql, mutations, queries } from "@/lib/graphql";
import { useAsyncData } from "@/hooks/useAsyncData";
import { useSession } from "@/hooks/useSession";
import type { Role, WorkspaceMember } from "@/lib/types";
import { formatDateTime, formatFullName } from "@/lib/format";
import {
  Alert,
  Avatar,
  Badge,
  Button,
  CopyButton,
  Field,
  LoadingBlock,
  Modal,
  PageHeader,
} from "@/components/ui";
import { Icon } from "@/components/icons";

interface Invitation {
  id: string;
  email: string;
  roleLabel: string;
  expiresAt: string;
}

export default function MembersPage() {
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);

  const members = useAsyncData(
    () =>
      gql<{ workspaceMembers: { edges: { node: WorkspaceMember }[] } }>(
        queries.members,
        { first: 100 },
      ),
    [],
  );
  // Only administrators may see invitations; for others the request is refused.
  const invitations = useAsyncData(
    () => api.get<{ invitations: Invitation[] }>("/rest/crm/invitations").catch(() => null),
    [],
  );
  const { session } = useSession();
  const [inviting, setInviting] = useState(false);
  const [email, setEmail] = useState("");
  const [inviteRole, setInviteRole] = useState("");
  const [link, setLink] = useState<{ email: string; link: string } | null>(null);
  const [leaving, setLeaving] = useState<WorkspaceMember | null>(null);
  const roles = useAsyncData(() => gql<{ getRoles: Role[] }>(queries.roles), []);

  if (members.loading || roles.loading || invitations.loading) {
    return <LoadingBlock label="Loading members…" />;
  }

  const rows = members.data?.workspaceMembers.edges.map((edge) => edge.node) ?? [];
  const roleList = roles.data?.getRoles ?? [];

  const canManage = Boolean(invitations.data);
  const assignable = roleList.filter((role) => role.canBeAssignedToUsers);

  async function run(id: string, action: () => Promise<void>) {
    setBusyId(id);
    setError(null);
    try {
      await action();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "The request failed.");
    } finally {
      setBusyId(null);
    }
  }

  const invite = () =>
    run("invite", async () => {
      const made = await api.post<{ invitation: Invitation; link: string }>("/rest/crm/invitations", {
        email: email.trim(),
        roleId: inviteRole,
      });
      setInviting(false);
      setEmail("");
      setLink({ email: made.invitation.email, link: made.link });
      invitations.reload();
    });

  const withdraw = (invitation: Invitation) =>
    run(invitation.id, async () => {
      await api.delete(`/rest/crm/invitations/${invitation.id}`);
      setNotice(`The invitation for ${invitation.email} no longer works.`);
      invitations.reload();
    });

  const remove = (member: WorkspaceMember) =>
    run(member.id, async () => {
      setLeaving(null);
      await api.delete(`/rest/crm/members/${member.id}`);
      setNotice(`${member.userEmail} no longer has access.`);
      members.reload();
    });

  async function changeRole(member: WorkspaceMember, roleId: string) {
    setBusyId(member.id);
    setError(null);
    try {
      await gql(mutations.updateMemberRole, {
        workspaceMemberId: member.id,
        roleId,
      });
      setNotice(`${formatFullName(member.name)} now has a new role.`);
      members.reload();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "Could not update role.");
    } finally {
      setBusyId(null);
    }
  }

  return (
    <>
      <PageHeader
        title="Members"
        description="People with access to this workspace."
        actions={
          canManage ? (
            <Button
              variant="primary"
              size="sm"
              onClick={() => {
                setInviteRole(assignable.find((role) => role.label === "Member")?.id ?? "");
                setInviting(true);
              }}
            >
              <Icon name="plus" size={15} />
              Invite
            </Button>
          ) : null
        }
      />

      {notice ? (
        <div style={{ marginBottom: 14 }}>
          <Alert tone="success" onDismiss={() => setNotice(null)}>
            {notice}
          </Alert>
        </div>
      ) : null}
      {error ? (
        <div style={{ marginBottom: 14 }}>
          <Alert tone="error" onDismiss={() => setError(null)}>
            {error}
          </Alert>
        </div>
      ) : null}

      <div className="card">
        <div className="card-header">
          <h2>{rows.length} member{rows.length === 1 ? "" : "s"}</h2>
          <Badge>
            <Icon name="shield" size={12} />
            Workspace access
          </Badge>
        </div>
        <div className="table-wrap">
          <table className="table">
            <thead>
              <tr>
                <th>Member</th>
                <th>Role</th>
                <th>Joined</th>
                <th style={{ textAlign: "right" }}>Assigned role</th>
              </tr>
            </thead>
            <tbody>
              {rows.map((member) => {
                const currentRole = member.roles?.[0];
                return (
                  <tr key={member.id}>
                    <td>
                      <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
                        <Avatar name={member.userEmail} src={member.avatarUrl} />
                        <div>
                          <div className="cell-title">{formatFullName(member.name) || member.userEmail}</div>
                          <div className="cell-sub">{member.userEmail}</div>
                        </div>
                      </div>
                    </td>
                    <td>
                      {currentRole ? <Badge tone="accent">{currentRole.label}</Badge> : <span className="faint">—</span>}
                    </td>
                    <td className="muted">{formatDateTime(member.createdAt)}</td>
                    <td>
                      <div className="inline-actions" style={{ justifyContent: "flex-end" }}>
                        <select
                          className="select"
                          style={{ maxWidth: 220 }}
                          value={currentRole?.id ?? ""}
                          aria-label={`Role of ${member.userEmail}`}
                          disabled={!canManage || busyId === member.id}
                          onChange={(event) => {
                            if (event.target.value) void changeRole(member, event.target.value);
                          }}
                        >
                          <option value="">Select role…</option>
                          {roleList
                            .filter((role) => role.canBeAssignedToUsers)
                            .map((role) => (
                              <option key={role.id} value={role.id}>
                                {role.label}
                              </option>
                            ))}
                        </select>
                        {canManage && member.userEmail !== session?.user?.email ? (
                          <Button
                            size="sm"
                            disabled={busyId === member.id}
                            aria-label={`Remove ${member.userEmail}`}
                            onClick={() => setLeaving(member)}
                          >
                            Remove
                          </Button>
                        ) : null}
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      </div>

      {invitations.data?.invitations.length ? (
        <div className="card" style={{ marginTop: 14 }}>
          <div className="card-header">
            <h2>Open invitations</h2>
          </div>
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>Email</th>
                  <th>Role</th>
                  <th>Expires</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {invitations.data.invitations.map((invitation) => (
                  <tr key={invitation.id}>
                    <td>{invitation.email}</td>
                    <td>
                      <Badge tone="accent">{invitation.roleLabel}</Badge>
                    </td>
                    <td className="muted">{formatDateTime(invitation.expiresAt)}</td>
                    <td>
                      <div className="inline-actions" style={{ justifyContent: "flex-end" }}>
                        <Button size="sm" disabled={busyId === invitation.id} onClick={() => void withdraw(invitation)}>
                          Withdraw
                        </Button>
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      ) : null}

      <Modal
        open={inviting}
        onClose={() => setInviting(false)}
        title="Invite someone"
        description="You get a link to send them. It works once, for 7 days."
        footer={
          <Button variant="primary" disabled={busyId === "invite" || !email.trim() || !inviteRole} onClick={() => void invite()}>
            Create link
          </Button>
        }
      >
        {error ? <Alert tone="error">{error}</Alert> : null}
        <Field label="Email" required>
          <input className="input" type="email" aria-label="Email" value={email} onChange={(event) => setEmail(event.target.value)} />
        </Field>
        <Field label="Role" required>
          <select className="select" aria-label="Role" value={inviteRole} onChange={(event) => setInviteRole(event.target.value)}>
            {assignable.map((role) => (
              <option key={role.id} value={role.id}>
                {role.label}
              </option>
            ))}
          </select>
        </Field>
      </Modal>

      <Modal
        open={Boolean(link)}
        onClose={() => setLink(null)}
        title="Invitation link"
        description={`Send this to ${link?.email ?? ""}. It is shown only now.`}
        footer={<CopyButton value={link?.link ?? ""} label="Copy link" />}
      >
        <input className="input mono" readOnly aria-label="Invitation link" value={link?.link ?? ""} />
      </Modal>

      <Modal
        open={Boolean(leaving)}
        onClose={() => setLeaving(null)}
        title="Remove from the workspace?"
        description={`${leaving?.userEmail ?? ""} is signed out at once. Their records stay. API keys they know keep working until revoked.`}
        footer={
          <Button variant="danger" onClick={() => leaving && void remove(leaving)}>
            Remove member
          </Button>
        }
      >
        {null}
      </Modal>

      <div className="notice" style={{ marginTop: 14 }}>
        <Icon name="shield" size={14} />
        Role changes are enforced on REST and GraphQL data operations.
      </div>
    </>
  );
}
