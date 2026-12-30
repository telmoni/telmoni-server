{{/*
The chart's name.
*/}}
{{- define "telmoni.name" -}}
{{- default .Chart.Name .Values.nameOverride | trunc 63 | trimSuffix "-" }}
{{- end }}

{{/*
The name every object's is built from: the release's, with the chart's
unless the release already says it.
*/}}
{{- define "telmoni.fullname" -}}
{{- if .Values.fullnameOverride }}
{{- .Values.fullnameOverride | trunc 63 | trimSuffix "-" }}
{{- else }}
{{- $name := default .Chart.Name .Values.nameOverride }}
{{- if contains $name .Release.Name }}
{{- .Release.Name | trunc 63 | trimSuffix "-" }}
{{- else }}
{{- printf "%s-%s" .Release.Name $name | trunc 63 | trimSuffix "-" }}
{{- end }}
{{- end }}
{{- end }}

{{/*
Labels every object carries. Call with (dict "root" . "component" "server").
*/}}
{{- define "telmoni.labels" -}}
helm.sh/chart: {{ printf "%s-%s" .root.Chart.Name .root.Chart.Version | replace "+" "_" | trunc 63 | trimSuffix "-" }}
{{ include "telmoni.selectorLabels" . }}
app.kubernetes.io/version: {{ .root.Values.image.tag | default .root.Chart.AppVersion | trunc 63 | quote }}
app.kubernetes.io/part-of: telmoni
app.kubernetes.io/managed-by: {{ .root.Release.Service }}
{{- end }}

{{/*
Labels that select a component's pods. They never change after an install.
*/}}
{{- define "telmoni.selectorLabels" -}}
app.kubernetes.io/name: {{ include "telmoni.name" .root }}
app.kubernetes.io/instance: {{ .root.Release.Name }}
app.kubernetes.io/component: {{ .component }}
{{- end }}

{{/*
The image: by digest when one is given, by tag otherwise.
*/}}
{{- define "telmoni.image" -}}
{{- $repository := required "image.repository: the registry path of the image you built" .Values.image.repository -}}
{{- if .Values.image.digest -}}
{{ $repository }}@{{ .Values.image.digest }}
{{- else -}}
{{ $repository }}:{{ required "image.tag or image.digest: which build of the image to run" .Values.image.tag }}
{{- end -}}
{{- end }}

{{- define "telmoni.serverServiceAccountName" -}}
{{- default (printf "%s-server" (include "telmoni.fullname" .)) .Values.server.serviceAccount.name }}
{{- end }}

{{- define "telmoni.migratorServiceAccountName" -}}
{{- default (printf "%s-migrator" (include "telmoni.fullname" .)) .Values.migrator.serviceAccount.name }}
{{- end }}

{{/*
The pod's and the container's security settings, the same for every workload:
no root, no privilege, no writes to its own filesystem.
*/}}
{{- define "telmoni.podSecurityContext" -}}
runAsNonRoot: true
runAsUser: 65532
runAsGroup: 65532
fsGroup: 65532
seccompProfile:
  type: RuntimeDefault
{{- end }}

{{- define "telmoni.containerSecurityContext" -}}
allowPrivilegeEscalation: false
readOnlyRootFilesystem: true
capabilities:
  drop:
    - ALL
{{- end }}

{{/*
The database as a NetworkPolicy peer list.
*/}}
{{- define "telmoni.databasePeers" -}}
{{- $db := .Values.networkPolicy.database -}}
{{- if and (empty $db.cidrs) (empty $db.podSelector) -}}
{{- fail "networkPolicy.database: give cidrs or a podSelector, or turn networkPolicy.enabled off" -}}
{{- end -}}
{{- range $db.cidrs }}
- ipBlock:
    cidr: {{ . | quote }}
{{- end }}
{{- if $db.podSelector }}
- podSelector:
    matchLabels:
      {{- toYaml $db.podSelector | nindent 6 }}
  {{- with $db.namespaceSelector }}
  namespaceSelector:
    matchLabels:
      {{- toYaml . | nindent 6 }}
  {{- end }}
{{- end }}
{{- end }}

{{/* The pre-install migration needs the same DNS and database access as the server. */}}
{{- define "telmoni.dnsAndDatabaseEgress" -}}
- to:
    - namespaceSelector: {}
      podSelector:
        matchLabels:
          k8s-app: kube-dns
    - namespaceSelector: {}
      podSelector:
        matchLabels:
          k8s-app: node-local-dns
  ports:
    - protocol: UDP
      port: 53
    - protocol: TCP
      port: 53
- to:
    {{- include "telmoni.databasePeers" . | nindent 4 }}
  ports:
    - protocol: TCP
      port: {{ .Values.networkPolicy.database.port }}
{{- end }}
