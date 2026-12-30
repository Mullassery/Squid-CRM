# Errors, logs and traces

Squid-CRM can send its errors, logs and traces to Datadog, Grafana, Elastic or any other tool that takes OpenTelemetry (OTLP). It sends nothing until you give it an address. PyOutreach, PyCustomerHub, Squid-CRM and PyReverseETL use the same settings, and a request that passes through several of them is one trace.

## Set it up

```bash
export OTEL_EXPORTER_OTLP_ENDPOINT=http://localhost:4318
export OTEL_RESOURCE_ATTRIBUTES=deployment.environment.name=production
```

Restart Squid-CRM and look for the service `squid-crm`.

| Setting | |
|---|---|
| `OTEL_EXPORTER_OTLP_ENDPOINT` | Where to send. `/v1/traces` and `/v1/logs` are added to it |
| `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT`, `OTEL_EXPORTER_OTLP_LOGS_ENDPOINT` | The full address for one kind only |
| `OTEL_EXPORTER_OTLP_HEADERS` | Headers such as a key: `name=value,name=value`. Keep it in your secret manager |
| `OTEL_SERVICE_NAME` | Another name than `squid-crm` |
| `OTEL_RESOURCE_ATTRIBUTES` | Added to everything, for example the environment |
| `OTEL_TRACES_SAMPLER`, `OTEL_TRACES_SAMPLER_ARG` | Fewer traces: `parentbased_traceidratio` and `0.1` keep one in ten |
| `OTEL_TRACES_EXPORTER=none`, `OTEL_LOGS_EXPORTER=none` | Turns one of them off |
| `OTEL_SDK_DISABLED=true` | Turns everything off |

Only OTLP over HTTP with protobuf is spoken, usually port 4318. The gRPC port 4317 does not work.

### Datadog

**Through the Datadog Agent**, which also takes logs if you allow it:

```bash
# For the Agent
DD_OTLP_CONFIG_RECEIVER_PROTOCOLS_HTTP_ENDPOINT=0.0.0.0:4318
DD_OTLP_CONFIG_LOGS_ENABLED=true
DD_LOGS_ENABLED=true
# For Squid-CRM
OTEL_EXPORTER_OTLP_ENDPOINT=http://localhost:4318
```

**Without an Agent**, straight to Datadog. The address depends on your Datadog site; take it from [Datadog's page](https://docs.datadoghq.com/opentelemetry/setup/otlp_ingest/):

```bash
OTEL_EXPORTER_OTLP_LOGS_ENDPOINT=https://<address for logs>/v1/logs
OTEL_EXPORTER_OTLP_TRACES_ENDPOINT=https://<address for traces>/v1/traces
OTEL_EXPORTER_OTLP_HEADERS=dd-api-key=<your key>
```

### Any other tool

Send to an [OpenTelemetry Collector](https://opentelemetry.io/docs/collector/), and let it pass everything on.

## What is sent

**Traces.** One span for each request and each webhook delivery (`send a webhook`), with the id of the event. The header `traceparent` is taken from the caller and sent on to the receivers of your webhooks, such as PyOutreach.

**Logs.** What `RUST_LOG` lets through (`info` without it): failed requests with their cause, webhooks and automation runs that did not work. An error during a request carries its trace id.

## What is not sent

- **Who a message was for, and what it said.** Before a log line leaves, email addresses, telephone numbers, long keys and everything after the `?` of an address are replaced with `[email]`, `[number]` or `[secret]`. Ids in the form of a UUID stay, so that you can find the record.
- **Addresses of requests.** A trace names the route, such as `/v1/customers/:id`, not the path.
- **Metrics.** There are none yet.

This looks for patterns. A person's name inside a database's or provider's error text is not recognised, so treat the logs as confidential.

If the address cannot be reached, Squid-CRM works on as before, and what could not be sent is lost. The logs on the screen are not changed by any of this.

## Tested

The code is the same as in PyOutreach, where an automated test sends to a stand-in for a Collector and reads what arrives: names, trace ids, headers, and that no address, number or key is in it. It has not been tried with a real Datadog account.
