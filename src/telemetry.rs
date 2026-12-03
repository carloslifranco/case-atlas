//! Configuração do OpenTelemetry, igual em todos os serviços.
//!
//! O código instrumenta com a biblioteca `tracing` (spans e eventos como `info!`) e com
//! instrumentos de métrica do OpenTelemetry. Esta função liga tudo aos três sinais:
//!
//! - Traces:  cada span do `tracing` vira um span OTel (camada tracing-opentelemetry).
//! - Logs:    cada evento do `tracing` vira um log OTel (camada appender-tracing). Como a camada
//!            de traces ativa o contexto do span em que o código está, cada log sai com o
//!            trace_id e o span_id dele. No terminal, cada linha também começa com o trace_id.
//! - Métricas: instrumentos criados com `opentelemetry::global::meter(...)`, enviados a cada
//!            OTEL_METRIC_EXPORT_INTERVAL milissegundos.
//!
//! Tudo vai por OTLP/HTTP para OTEL_EXPORTER_OTLP_ENDPOINT (no compose, o container `lgtm`).

use std::time::Instant;

use anyhow::Result;
use axum::http::HeaderMap;
use opentelemetry::trace::{TraceContextExt, TraceId, TracerProvider as _};
use opentelemetry::{Context, global};
use opentelemetry_appender_tracing::layer::OpenTelemetryTracingBridge;
use opentelemetry_http::{HeaderExtractor, HeaderInjector};
use opentelemetry_otlp::{LogExporter, MetricExporter, SpanExporter};
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::logs::SdkLoggerProvider;
use opentelemetry_sdk::metrics::SdkMeterProvider;
use opentelemetry_sdk::propagation::TraceContextPropagator;
use opentelemetry_sdk::trace::SdkTracerProvider;
use tracing::{Event, Subscriber};
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::time::{FormatTime, SystemTime};
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer, filter::filter_fn};

/// Guarda os provedores. Ao sair de `main`, o `Drop` envia o que ainda está na fila.
pub struct Telemetry {
    tracer: SdkTracerProvider,
    meter: SdkMeterProvider,
    logger: SdkLoggerProvider,
}

pub fn init(service_name: &'static str) -> Result<Telemetry> {
    let resource = Resource::builder().with_service_name(service_name).build();

    let tracer = SdkTracerProvider::builder()
        .with_batch_exporter(SpanExporter::builder().with_http().build()?)
        .with_resource(resource.clone())
        .build();
    let meter = SdkMeterProvider::builder()
        .with_periodic_exporter(MetricExporter::builder().with_http().build()?)
        .with_resource(resource.clone())
        .build();
    let logger = SdkLoggerProvider::builder()
        .with_batch_exporter(LogExporter::builder().with_http().build()?)
        .with_resource(resource)
        .build();

    // W3C Trace Context: é o cabeçalho `traceparent` que leva o trace de um serviço ao outro.
    global::set_text_map_propagator(TraceContextPropagator::new());
    global::set_meter_provider(meter.clone());

    // Os logs do próprio OpenTelemetry vão só para o terminal: exportá-los por OTLP
    // poderia criar um laço (exportar um log gera outro log).
    let otel_logs = OpenTelemetryTracingBridge::new(&logger)
        .with_filter(filter_fn(|meta| !meta.target().starts_with("opentelemetry")));

    tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with(tracing_opentelemetry::layer().with_tracer(tracer.tracer(service_name)))
        .with(otel_logs)
        .with(tracing_subscriber::fmt::layer().with_ansi(false).event_format(LogLine))
        .init();

    Ok(Telemetry { tracer, meter, logger })
}

impl Drop for Telemetry {
    fn drop(&mut self) {
        let _ = self.tracer.shutdown();
        let _ = self.meter.shutdown();
        let _ = self.logger.shutdown();
    }
}

/// Grava no span o atributo `elapsed_ms`: a duração medida com relógio monotônico.
///
/// O início e o fim de um span OTel vêm do relógio do sistema, que pode pular. Medimos isso na
/// VM do Docker Desktop no Windows: ele salta cerca de +0,6 s a cada 30 s, e um span que atravessa
/// o salto fica 0,6 s mais longo. O relógio monotônico não pula, e a análise usa este atributo
/// quando ele existe. O span precisa declarar o campo: `elapsed_ms = Empty`.
pub fn record_elapsed(span: &tracing::Span, start: Instant) {
    span.record("elapsed_ms", start.elapsed().as_secs_f64() * 1000.0);
}

/// Lado de quem recebe a chamada: lê o `traceparent` dos cabeçalhos HTTP.
/// O span do servidor usa isso como pai, e o trace continua o mesmo do chamador.
pub fn extract_context(headers: &HeaderMap) -> Context {
    global::get_text_map_propagator(|p| p.extract(&HeaderExtractor(headers)))
}

/// Lado de quem chama: escreve o `traceparent` do span atual nos cabeçalhos HTTP.
pub fn inject_context(cx: &Context, headers: &mut HeaderMap) {
    global::get_text_map_propagator(|p| p.inject_context(cx, &mut HeaderInjector(headers)));
}

/// Formato do terminal, uma linha por evento:
///   2026-12-03T16:14:00.063Z  INFO trace_id=7b4e58... agent: tarefa concluída outcome="ok" ...
/// Os campos dos spans ficam de fora (já estão no trace); o trace_id liga a linha ao trace.
struct LogLine;

impl<S, N> FormatEvent<S, N> for LogLine
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(&self, ctx: &FmtContext<'_, S, N>, mut writer: Writer<'_>, event: &Event<'_>) -> std::fmt::Result {
        SystemTime.format_time(&mut writer)?;
        let meta = event.metadata();
        write!(writer, " {:>5} ", meta.level())?;
        let trace_id = Context::map_current(|cx| cx.span().span_context().trace_id());
        if trace_id != TraceId::INVALID {
            write!(writer, "trace_id={trace_id} ")?;
        }
        write!(writer, "{}: ", meta.target())?;
        ctx.field_format().format_fields(writer.by_ref(), event)?;
        writeln!(writer)
    }
}

/// Espera Ctrl+C ou SIGTERM (o `docker stop`), para o servidor encerrar sem perder telemetria.
pub async fn shutdown_signal() {
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("instalando handler de SIGTERM");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {},
        _ = sigterm.recv() => {},
    }
}
