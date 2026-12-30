# PyOutreach messages in Squid-CRM

PyOutreach owns journeys and sending. Squid-CRM shows what it sent and how
people reacted: on the contact's timeline, under **Emails & messages**, and as
fields to filter by ([below](#fields)).

```
PyOutreach    ──/v1/message-outcomes──▶ PyReverseETL ──webhook──▶ Squid-CRM timeline
PyCustomerHub ──/identities/changes───▶ PyReverseETL ──webhook──▶ Squid-CRM
```

No product reads another's database. Squid-CRM sends nothing on to other
systems when these events arrive, so there is no loop. The events are described
in [`schemas/shared`](../schemas/shared/README.md).

## 1. The messages

Create an API key in Squid-CRM (Settings → API keys) whose role may update
records, and a `read_only` key in PyOutreach, then:

```bash
pyreverseetl create-workflow outreach_messages "PyOutreach messages" api outcomes \
  --source-config '{"url": "https://outreach.example/v1/message-outcomes", "id_field": "event_id", "auth": {"type": "bearer", "token": "<PyOutreach key>"}}'
pyreverseetl create-activation messages_to_crm outreach_messages webhook \
  --dest-config '{"url": "https://crm.example/rest/crm/ingest/pyoutreach/messages", "auth": {"type": "bearer", "token": "<API key>"}}'
pyreverseetl execute messages_to_crm --idempotency-store messages.db --dlq-store messages-dlq.db
pyreverseetl replay messages_to_crm --idempotency-store messages.db --dlq-store messages-dlq.db
```

Run both on a schedule. The first goes on where it stopped; the second sends
again what Squid-CRM could not take.

## 2. Which person a customer is

PyOutreach calls people by `customer_id`:

- **People come straight from Squid-CRM** (PyOutreach's Squid-CRM source): it is
  the person's id here. Nothing else to do.
- **People come through PyCustomerHub**: it is a Hub profile id. The Hub knows
  the person's id from Squid-CRM's own webhooks, and hands it back:

```bash
pyreverseetl create-workflow hub_people "Hub profiles of CRM people" api people \
  --source-config '{"url": "https://hub.example/identities/changes", "id_field": "global_customer_id", "auth": {"type": "bearer", "token": "<read-only Hub key>"}}'
pyreverseetl create-activation people_to_crm hub_people webhook \
  --dest-config '{"url": "https://crm.example/rest/crm/ingest/pyoutreach/people", "auth": {"type": "bearer", "token": "<API key>"}}'
pyreverseetl execute people_to_crm --idempotency-store people.db --dlq-store people-dlq.db
```

## 3. Follow-ups

When somebody in PyOutreach, or an agent there, asks sales to follow up on a
conversation, a task appears here: "Follow up: enterprise pricing", due in a
day, on the person's page. One conversation has one open task. Asked again, the
task is brought up to date. After it is done, the next request makes a new one.
PyOutreach never changes a deal, a stage or an amount.

## What Squid-CRM does with a row

Both addresses take one JSON object or an array of them, and answer with counts:
`applied`, `duplicates`, `unmatched`, `ignored`.

- One timeline entry per message. Its events may arrive in any order and more
  than once.
- A message for an unknown person is kept without one and linked as soon as the
  Hub's answer arrives.
- Events of other kinds are ignored. Flat rows, such as from a
  warehouse, are accepted too.
- What a person wrote is an entry of its own, `"direction": "in"`, with the
  event `message.received`. `author` says who on the team answered.
- `reason` says why a message failed. It is shown on the event.
- `unsubscribed` is shown, not enforced: consent and suppression stay with the
  system that sends.
- Erasure and access requests cover these entries like the rest of a person's
  timeline.

Message bodies and subjects are not in PyOutreach's events; the timeline names
the template and journey.

## Fields

| Email | WhatsApp | |
|---|---|---|
| `emailsSent` | `whatsappSent` | Messages that went out |
| `emailsOpened` | `whatsappEngaged` | Of those: read, clicked or answered |
| | `whatsappFailed` | Did not arrive |
| `lastEmailedAt` | `lastWhatsappAt` | |
| `lastEngagedAt` | `lastWhatsappReplyAt` | WhatsApp: their last message |
| `emailUnsubscribed` | `whatsappUnsubscribed` | |

`unsubscribed` is true for either, as before.

## One WhatsApp number, one route

A number can be connected here through a messaging provider (Settings → Calls
and messages) or in PyOutreach. With both, each message is shown twice, because
the two know it by different ids. Use PyOutreach's for a number it sends from.
