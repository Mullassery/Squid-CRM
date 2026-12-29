# Plan: what the new CRM features need downstream

Leads, scores, web forms, response deadlines, automation rules and calls are new
in Squid-CRM. This plan says what has to change in PyCustomerHub, PyReverseETL,
PyOutreach and Voxora-Studio before they can use them. Only Voxora-Studio
has changed so far (section 4). It was checked against each repository's `main` on 2026-12-28.

**Nothing breaks meanwhile.** The new events (`lead.*`, `form.*`, `activity.*`,
`automation.*`) go only to webhooks that name them, never to a webhook on `*`.

## Who does what

| System | Job |
| --- | --- |
| Squid-CRM | Leads, scores, form answers, the timeline |
| PyCustomerHub | One profile per human, audiences, consent decisions. **Optional, recommended** |
| PyReverseETL | Carries data, with consent, erasure and restriction checks |
| PyOutreach | Journeys, and messages: email, push, SMS, WhatsApp |
| Voxora-Studio | Calls: campaigns, consent and calling hours before every dial |

PyOutreach and Voxora-Studio share the work: PyOutreach decides **when** somebody
is contacted, and Voxora-Studio makes the call if the step is a call. Voxora-Studio
sends no SMS or WhatsApp.

## Two routes

```
Recommended                                          ┌─▶ PyOutreach     messages
Squid-CRM ──▶ PyCustomerHub ──▶ PyReverseETL ────────┤
                                                     └─▶ Voxora-Studio  calls

Without the Hub                                      ┌─▶ PyOutreach
Squid-CRM ───────────────────▶ PyReverseETL ─────────┤
                                                     └─▶ Voxora-Studio

Back, in both                PyOutreach ──▶ PyReverseETL ──▶ Squid-CRM timeline
                             Voxora-Studio ────────────────▶ Squid-CRM timeline
```

| | With the Hub | Without |
| --- | --- | --- |
| A lead who becomes a person | One profile | Two customers, unless PyOutreach and Voxora-Studio follow the conversion themselves |
| Consent | One decision for messages and calls | Each tool keeps its own `consent.v1` record. PyConsent has to feed both |
| Audiences | From all systems | From Squid-CRM's fields only |
| Not called and messaged at once | The Hub can hold one contact history | Read from Squid-CRM's timeline, minutes late |
| Setup | One more service | Fewer parts |

Choose one route per workspace. With both, the same person arrives under two ids.
PyOutreach already refuses this: its Squid-CRM webhook works only without the Hub.

## Order

1. Squid-CRM: done, except the view in [No Hub](#5-the-route-without-the-hub).
2. Voxora-Studio reports calls to Squid-CRM's new route: done, in Voxora-Studio 0.8.0.
3. PyCustomerHub knows leads and form answers.
4. PyReverseETL carries lead audiences to both.
5. PyOutreach and Voxora-Studio act on leads.
6. The two are joined: a call as a step in a journey.
7. Per workspace, subscribe the Hub to `lead.*`, `form.submitted`,
   `activity.created` and `activity.reported`, each by its full name. Undo by
   removing the subscription.

## 1. PyCustomerHub

Today `POST /v1/squid-crm` accepts five objects and four actions and answers 400
to anything else. Consent is always empty. It has no link to Voxora-Studio.

1. **Accept leads.** Register `squid.lead@1.0`. Identify by `crm_lead_id`, a new
   namespace, plus email and phone. Do not reuse `crm_id`: it holds person ids.
2. **Join on conversion.** Link the lead's profile to `convertedPersonId`. A
   restriction on either has to hold for both afterwards.
3. **Answer unknown events with 2xx and "ignored".** A 400 makes Squid-CRM retry
   and then report a failed delivery.
4. **Score as its own mixin** (`squid/lead@1.0`: score, status, source), marked
   as profiling, so audiences can use it and an objection can switch it off.
5. **Form answers as evidence.** Text, purposes, answer, time and privacy notice
   address from `form.submitted`. See [Consent](#consent).
6. **Erase on `lead.deleted` and `person.deleted`.** Both are only stored as
   events today. `*.soft_deleted` should end activation, not erase.
7. **A decision for calls.** Decisions exist for messages only; add
   `CALL_MARKETING` on the purpose `marketing_calls`.
8. **An audience view for Voxora-Studio,** like `pyoutreach_audience_changes`,
   with phone number, time zone and that decision.
9. **Last contact:** time and channel of the last call and message, no content.
10. **Retention** for all of the above.

Done when a lead posted twice gives one profile, a converted lead gives one
profile with both ids, and erasing the person leaves neither.

## 2. PyReverseETL

Today it reads databases and files, not HTTP APIs. It can write to Squid-CRM
(people and companies) and to any webhook. There is no Voxora-Studio destination.

1. **Voxora-Studio as a destination.** The generic webhook does not fit: it sends
   one request per record, and `import-audience` makes a new campaign for each
   request, so 500 people would become 500 campaigns.
2. **Removals too.** A lead that leaves an audience, converts or objects has to
   reach both tools as a removal, not only be missing from the next run.
3. **Consent, erasure and restriction checks on** for both. They exist, and are
   switched on per sync. Off should need a stated reason. The purpose is
   `marketing_calls` for calls and `marketing_email` for email: one does not
   stand for the other.
4. **Leads in the Squid-CRM adapter,** with an allowlist: status, owner and
   custom fields. Never the score: Squid-CRM computes it.
5. **Restriction before write-back.** Nothing is written to a restricted lead.
6. **No phone numbers or message text** in the dead-letter queue or idempotency
   store. Keep ids and an error code. For calls this matters most: every row
   carries a number.
7. **Squid-CRM's 409** for an erased person is final, not a reason to retry.

Done when somebody who withdraws consent between two runs is removed from both
tools at the next one, and a failed run leaves no phone number in any table.

## 3. PyOutreach

Today leads are ignored and a person without a recorded permission is held. A
journey can start from any webhook, with `customer_path` saying where the
customer's id is, so Squid-CRM's `automation.triggered` can start one already if
`["data", "id"]` is an id PyOutreach knows.

1. **A lead is a customer from the start** (recommended), keyed by the Hub
   profile, or by the lead's id without the Hub.
2. **Check Squid-CRM's signature** on that webhook. Today only the secret address
   protects it.
3. **Entry conditions:** score at least N, status, source.
4. **Exit conditions:** converted, unqualified, a salesperson called or wrote,
   the lead replied, restricted, erased.
5. **Pause** while Squid-CRM's `respondBy` is open, so a new lead does not get an
   automatic message and a personal call at once.
6. **An objection to profiling:** such a person may get messages they agreed to,
   but never because of a score.
7. **SMS and WhatsApp need purposes of their own** in PyConsent, which has
   marketing by email and by phone call only. Until then they need the Hub's
   permission, as today.

Done when each exit condition stops a running journey before its next message.

## 4. Voxora-Studio

Today it reads people from Squid-CRM, not leads. It checks consent for
`marketing_calls`, blocked numbers and calling hours before each dial. A person
at a time, on request, it writes the result back as a note.

**Points 1 to 3 are done** on Voxora-Studio's `main` (pull request 5,
2026-12-29), with the consent and calling-hours checks for single calls that
section 6 asks for, and part of orchestrator 0.8.0. The text below describes
version 0.7.0.

1. **Report calls, not notes.** In `create_call_activity`, post the same values
   to `POST /rest/crm/ingest/voxora/calls` with `personId` or `leadId`
   ([`crm-api.md`](./crm-api.md#calls-from-voxora-studio)), and fall back to the
   note on 404. A note is no call to Squid-CRM: it meets no deadline, starts no
   rule and is missing from the call list.
2. **Send it when the call ends,** not only when somebody asks for it.
3. **Audience contacts must keep their CRM id.** `import-audience` stores them
   under `audience-squid-crm`. For those contacts the write-back is refused
   ("did not come from this CRM connection"), and `person.deleted` from
   Squid-CRM does not block them. **A person deleted in the CRM can still be
   called.** Fix this before any audience goes to Voxora-Studio.
4. **Import into an existing campaign,** add and remove by outside id, safe to
   repeat.
5. **Leads:** accept `lead.*` webhooks and `leadId`; follow a conversion.
6. **Consent as `consent.v1` with the import.** Today an import carries a plain
   yes or no, which has no purpose, date or source to show later.
7. **Restrictions.** Squid-CRM's people list does not say who is restricted.
   Until PyDSR reaches Voxora-Studio for every request, do not import from it
   directly.

Done when a call to a lead shows on its timeline without anybody asking, and a
person deleted, restricted or withdrawn a second before the dial is not called.

## 5. The route without the Hub

PyReverseETL cannot read Squid-CRM's API, so Squid-CRM has to offer a view, one
per workspace, as the Hub and PyOutreach do: leads and people who are not
restricted, deleted or erased, with id, email, phone, status, score and time of
change, for a role that may read nothing else. Then:

- To PyOutreach: people already go by Squid-CRM's webhook. The view adds leads
  and audiences (`/v1/sources/pyreverseetl/audience-changes`).
- To Voxora-Studio: through the destination in section 2.
- Consent: each `consent.v1` record goes from PyConsent to both tools. Without
  one, PyOutreach holds the message and Voxora-Studio refuses the call.
- Conversion: both tools need `convertedPersonId` to join the two ids.

## 6. PyOutreach and Voxora-Studio together

A journey such as: email, wait two days, call if it was not opened, email again
if nobody answered. The pieces mostly exist:

| Piece | Today | Missing |
| --- | --- | --- |
| A journey step that starts a call | PyOutreach's webhook step can call `POST /api/v1/voice-sessions` | Voxora-Studio wants its API token in a header, and a header would store it in the journey. Read it from a named secret, or accept PyOutreach's signature |
| Permission to call | Voxora-Studio refuses without consent, and a journey goes on at `on_failure` | Tell "no consent" from "engine down" in the journey |
| Calling hours and expired consent | Checked before each dial of a campaign | Voice sessions check neither: a journey could call at night, or on consent that has run out |
| The result back in the journey | Signed `voice_session.*` events, and PyOutreach can wait for an event | The event names the session, not the customer. Add the customer's id |
| A shared limit on contacts | PyOutreach limits its own messages | Count calls too |
| Restrictions | PyOutreach skips webhook steps for people who refuse sharing | |

**Never both at once.** One system decides: PyOutreach while a journey runs.
Voxora-Studio's own campaigns leave out everybody who is in a journey with a call
step. A salesperson's open deadline in Squid-CRM goes before both.

## Consent

| Question | Plan |
| --- | --- |
| Who decides? | PyConsent, or the Hub where PyConsent is not used. Squid-CRM records what was asked and answered; it does not decide |
| Does agreeing to email allow a call? | No. `marketing_email` and `marketing_calls` are separate, and automatic calls have stricter rules in many countries. Ask in the form for each |
| Who receives the form's evidence? | One system. With PyConsent: PyConsent, as `consent.v1` with context `form`. Without: the Hub's consent records |
| Is a ticked box enough? | Only for the purposes it names. Where double opt-in is expected, PyOutreach confirms the address first |
| An unticked box? | Not a withdrawal of an older consent, and not a permission |
| Somebody else's number typed into a form? | Possible: a form proves nothing about who filled it in. Confirm before an automatic call |
| Withdrawal | To PyConsent, and from there to PyOutreach, Voxora-Studio and the Hub. "Do not call me again", said in a call, has to go the same way |
| Do-not-call registers | Not consent. Voxora-Studio's blocked numbers |

## Requests from data subjects

PyDSR has to send every request to every system. Squid-CRM does not pass a
restriction or correction on; it only sends `*.deleted` webhooks.

| Request | Squid-CRM now | Still needed downstream |
| --- | --- | --- |
| Access | Leads, form answers, consent wording, scores, calls | Hub: lead profile and evidence. PyOutreach: journeys entered because of a score. Voxora-Studio already answers with calls and transcripts |
| Correction | People and leads | The others read the change from `lead.updated` |
| Erasure | Also calls, rule history and form answers | All find people by lead id and phone as well as email. Recordings are at the phone provider: Voxora-Studio lists them, and somebody deletes them there |
| Restriction | No score, no rule, no AI, no export; carried over on conversion and merging | Hub: no audience. PyReverseETL: skip. PyOutreach: hold. Voxora-Studio: no dial, as today |
| Objection to profiling | Score removed | Hub drops the trait; no journey or campaign by score |
| Review of an automated decision | Answers with the score and its reasons | PyOutreach and Voxora-Studio answer for what a score started |

## Privacy risks to settle before release

| Risk | Where | Measure |
| --- | --- | --- |
| Somebody deleted in the CRM is called | Voxora-Studio | Section 4, point 3 |
| People do not know they talk to a machine | Voxora-Studio | Say so at the start of the call; many countries require it |
| Recording without telling people | Voxora-Studio, phone provider | Off unless the operator confirms the legal ground |
| Practice calls look real | Squid-CRM | Done: simulated calls are not stored |
| Transcripts spread | Squid-CRM, Hub | Not sent. Squid-CRM keeps outcome and time only |
| Scores decide who is called | All | Order work with them; assess before anything with legal or similar effect |
| Sensitive data in a form's free text | Squid-CRM, Hub | Do not send `description` on by default |
| Phone numbers in logs and queues | PyReverseETL, webhook logs | Ids only, and a retention period |
| Two systems disagree on consent | All | The strictest answer wins |

## One test across all of them

Run it on both routes. Send a form with the boxes for email and calls ticked. The
lead gets a score, enters a journey, receives one message, and is called after it
is not opened. The call is on the timeline and the deadline is met. Then withdraw
consent to calls: messages go on, calls stop. Then restrict: score, audience,
journey and campaign end. Then erase: no system finds the email, the phone number
or the lead id, and sending the form again is refused.

## Decisions for you

1. Is a lead a customer in PyOutreach and Voxora-Studio from the start
   (recommended), or only once converted?
2. Is PyConsent required for form consent (recommended), or may the Hub record it?
3. May a journey start a call (recommended, once voice sessions check calling hours and expiry), or
   do calls stay in Voxora-Studio's own campaigns?
