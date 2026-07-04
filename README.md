# pass-bridge

Requirements: paid Proton plan with CLI access (Pass Plus and up), ESO ≥ v0.9

Steps:

- create a dedicated vault
- create a PAT scoped to that vault:

    ```sh
    pass-cli login
    pass-cli pat create
    ```

- create secret in cluster manually

    ```yaml
    apiVersion: v1
    kind: Secret
    metadata:
      name: pass-bridge-pat
      namespace: pass-bridge
    stringData:
      token: "<PAT>"
    ```

- generate bridge client token

    ```yaml
    openssl rand -hex 32
    ```

- create secret manually:

    ```yaml
    apiVersion: v1
    kind: Secret
    metadata:
      name: pass-bridge-client-token
      namespace: pass-bridge
    stringData:
      token: "<TOKEN>"
    ```

- create service

    ```yaml
    apiVersion: v1
    kind: Service
    metadata:
      name: pass-bridge
      namespace: pass-bridge
      labels:
        app.kubernetes.io/name: pass-bridge
    spec:
      selector:
        app.kubernetes.io/name: pass-bridge
      ports:
        - name: http
          port: 8080
          targetPort: http
    ---
    apiVersion: v1
    kind: Namespace
    metadata:
      name: pass-bridge
      labels:
        app.kubernetes.io/name: pass-bridge
    ---
    apiVersion: networking.k8s.io/v1
    kind: NetworkPolicy
    metadata:
      name: pass-bridge
      namespace: pass-bridge
    spec:
      podSelector:
        matchLabels:
          app.kubernetes.io/name: pass-bridge
      policyTypes: [Ingress, Egress]
      ingress:
        - from:
            - namespaceSelector:
                matchLabels:
                  kubernetes.io/metadata.name: external-secrets
          ports:
            - port: 8080
      egress:
        - to: []
          ports:
            - port: 53
              protocol: UDP
            - port: 53
              protocol: TCP
      - to: []
        ports:
          - port: 443
  ---
  apiVersion: apps/v1
  kind: Deployment
  metadata:
    name: pass-bridge
    namespace: pass-bridge
    labels:
      app.kubernetes.io/name: pass-bridge
  spec:
    replicas: 1
    selector:
      matchLabels:
        app.kubernetes.io/name: pass-bridge
    template:
      metadata:
        labels:
          app.kubernetes.io/name: pass-bridge
      spec:
        automountServiceAccountToken: false
        securityContext:
          runAsNonRoot: true
          runAsUser: 65532
          runAsGroup: 65532
          seccompProfile:
            type: RuntimeDefault
        containers:
          - name: pass-bridge
            image: pass-bridge:0.1
            ports:
              - name: http
                containerPort: 8080
            env:
              - name: PROTON_PASS_PERSONAL_ACCESS_TOKEN
                valueFrom:
                  secretKeyRef:
                    name: pass-bridge-pat
                    key: token
              - name: BRIDGE_TOKEN_FILE
                value: /etc/pass-bridge/client-token/token
              - name: BRIDGE_CACHE_TTL_SECS
                value: "60"
            volumeMounts:
              - name: client-token
                mountPath: /etc/pass-bridge/client-token
                readOnly: true
              - name: session
                mountPath: /session
              - name: home
                mountPath: /home/bridge
              - name: tmp
                mountPath: /tmp
            securityContext:
              allowPrivilegeEscalation: false
              readOnlyRootFilesystem: true
              capabilities:
                drop: ["ALL"]
            livenessProbe:
              httpGet:
                path: /healthz
                port: http
              periodSeconds: 10
            readinessProbe:
              httpGet:
                path: /readyz
                port: http
              initialDelaySeconds: 2
              periodSeconds: 10
            resources:
              requests:
                cpu: 50m
                memory: 64Mi
              limits:
                memory: 256Mi
        volumes:
          - name: client-token
            secret:
              secretName: pass-bridge-client-token
          - name: session
            emptyDir:
              medium: Memory
          - name: home
            emptyDir:
              medium: Memory
          - name: tmp
            emptyDir: {}
  ```

- create a secret store

    ```yaml
    apiVersion: external-secrets.io/v1
    kind: ClusterSecretStore
    metadata:
      name: proton-pass
    spec:
      provider:
        webhook:
          url: "http://pass-bridge.pass-bridge.svc:8080/v1/get/{{ .remoteRef.key }}"
          headers:
            Authorization: "Bearer {{ .auth.token }}"
          timeout: 30s
          secrets:
            - name: auth
              secretRef:
                name: pass-bridge-client-token
                key: token
                namespace: pass-bridge
    ```

- create secret

    ```yaml
    apiVersion: external-secrets.io/v1
    kind: ExternalSecret
    metadata:
      name: postgres-prod-all
    spec:
      refreshInterval: 1h
      secretStoreRef:
        name: proton-pass
        kind: SecretStore
      target:
        name: postgres-prod-all
      dataFrom:
        - extract:
            key: "k8s-secrets/postgres-prod"
    ```
