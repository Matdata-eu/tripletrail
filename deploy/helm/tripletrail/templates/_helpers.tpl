{{/* The chart's name. */}}
{{- define "tripletrail.name" -}}
{{- default .Chart.Name .Values.nameOverride | trunc 63 | trimSuffix "-" }}
{{- end }}

{{/* A fully qualified name for the release's objects. */}}
{{- define "tripletrail.fullname" -}}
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

{{- define "tripletrail.labels" -}}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version | replace "+" "_" | trunc 63 | trimSuffix "-" }}
{{ include "tripletrail.selectorLabels" . }}
app.kubernetes.io/version: {{ .Values.image.tag | default .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
{{- end }}

{{- define "tripletrail.selectorLabels" -}}
app.kubernetes.io/name: {{ include "tripletrail.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end }}

{{- define "tripletrail.serviceAccountName" -}}
{{- if .Values.serviceAccount.create }}
{{- default (include "tripletrail.fullname" .) .Values.serviceAccount.name }}
{{- else }}
{{- default "default" .Values.serviceAccount.name }}
{{- end }}
{{- end }}

{{/* The Secret holding the chart-made tokens. */}}
{{- define "tripletrail.secretName" -}}
{{- include "tripletrail.fullname" . }}-tokens
{{- end }}

{{/* Whether the chart makes a Secret for the tokens. */}}
{{- define "tripletrail.makesSecret" -}}
{{- if or (and .Values.adminToken.value (not .Values.adminToken.existingSecret)) (and .Values.updateToken.value (not .Values.updateToken.existingSecret)) }}true{{ end }}
{{- end }}

{{/* The env entry for a token: from an existing Secret, or the chart's. */}}
{{- define "tripletrail.tokenEnv" -}}
{{- $token := index . 0 }}{{- $envName := index . 1 }}{{- $root := index . 2 }}
{{- if or $token.existingSecret $token.value }}
- name: {{ $envName }}
  valueFrom:
    secretKeyRef:
      name: {{ $token.existingSecret | default (include "tripletrail.secretName" $root) }}
      key: {{ $token.key }}
{{- end }}
{{- end }}

{{/* The PersistentVolumeClaim for /data. */}}
{{- define "tripletrail.claimName" -}}
{{- .Values.persistence.existingClaim | default (printf "%s-data" (include "tripletrail.fullname" .)) }}
{{- end }}

{{/*
Secure by default (#401): the server listens on every interface of the pod, so it refuses to
start when anyone could change data or manage datasets. Fail the install with the same choices
instead of a pod in CrashLoopBackOff.
*/}}
{{- define "tripletrail.checkOpen" -}}
{{- $update := or .Values.updateToken.value .Values.updateToken.existingSecret -}}
{{- $admin := or .Values.adminToken.value .Values.adminToken.existingSecret -}}
{{- if not (or .Values.authConfig.enabled (and $update $admin) .Values.open) -}}
{{- fail "anyone who reaches TripleTrail could change data or manage datasets. Choose one: authConfig.enabled=true to identify callers, both adminToken and updateToken, or open=true to serve it open for changes" -}}
{{- end -}}
{{- end -}}

{{/* The cluster's name for --failover (#780): the Leases are named NAME-DATASET. */}}
{{- define "tripletrail.failoverName" -}}
{{- .Values.failover.name | default (include "tripletrail.fullname" .) }}
{{- end }}

{{/* The headless Service that gives each member of a failover cluster its address. */}}
{{- define "tripletrail.membersService" -}}
{{- printf "%s-members" (include "tripletrail.fullname" .) | trunc 63 | trimSuffix "-" }}
{{- end }}

{{/* The Service that reaches the leader of the dataset given as `name`. */}}
{{- define "tripletrail.leaderService" -}}
{{- $root := index . 0 }}{{- $dataset := index . 1 }}
{{- $name := printf "%s-leader-%s" (include "tripletrail.fullname" $root) $dataset }}
{{- if gt (len $name) 63 }}
{{- fail (printf "failover.enabled: the Service of %s's leader would be named %s, longer than Kubernetes allows (63): shorten the release's name or the dataset's" $dataset $name) }}
{{- end }}
{{- $name }}
{{- end }}

{{/*
--follow for every member of a failover cluster: each dataset with every member's URL of it,
its own included (a member skips its own), as NAME=URL0,URL1,...,NAME2=URL0,...
*/}}
{{- define "tripletrail.failoverFollow" -}}
{{- $root := . }}
{{- $members := include "tripletrail.membersService" . }}
{{- $list := list }}
{{- range $dataset := .Values.datasets }}
{{- range $i, $_ := until (int $root.Values.failover.members) }}
{{- $url := printf "http://%s-%d.%s.%s.svc:%v/%s" (include "tripletrail.fullname" $root) $i $members $root.Release.Namespace $root.Values.service.port $dataset }}
{{- if eq $i 0 }}
{{- $list = append $list (printf "%s=%s" $dataset $url) }}
{{- else }}
{{- $list = append $list $url }}
{{- end }}
{{- end }}
{{- end }}
{{- join "," $list }}
{{- end }}

{{/* What a failover cluster needs from the values (#780). */}}
{{- define "tripletrail.checkFailover" -}}
{{- if .Values.failover.enabled -}}
{{- if not (or .Values.adminToken.value .Values.adminToken.existingSecret) -}}
{{- fail "failover.enabled needs adminToken: the members read each other's datasets with it" -}}
{{- end -}}
{{- if not .Values.datasets -}}
{{- fail "failover.enabled needs datasets: the datasets the members keep" -}}
{{- end -}}
{{- if or .Values.attach .Values.aliases .Values.readOnly -}}
{{- fail "failover.enabled keeps only `datasets`: attach, aliases and readOnly are not for a failover cluster" -}}
{{- end -}}
{{- if lt (int .Values.failover.members) 2 -}}
{{- fail "failover.members: at least 2 (3 by default)" -}}
{{- end -}}
{{- if or (lt (int .Values.failover.syncReplicas) 1) (ge (int .Values.failover.syncReplicas) (int .Values.failover.members)) -}}
{{- fail "failover.syncReplicas: at least 1, and fewer than failover.members" -}}
{{- end -}}
{{- range .Values.datasets -}}
{{- if or (not (regexMatch "^[a-z0-9]([-a-z0-9]*[a-z0-9])?$" .)) (gt (len .) 56) -}}
{{- fail (printf "failover.enabled: the dataset %q needs a name of at most 56 lower-case letters, digits and '-' (Kubernetes names its Lease, Service and label after it)" .) -}}
{{- end -}}
{{- end -}}
{{- end -}}
{{- end -}}
