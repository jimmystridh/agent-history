use anyhow::{Context, Result};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use tempfile::TempDir;

pub(crate) fn setup_demo_data() -> Result<(TempDir, PathBuf)> {
    let temp_dir = tempfile::Builder::new()
        .prefix("agent-history-demo-")
        .tempdir()
        .context("Failed to create temp directory for demo data")?;

    let projects_dir = temp_dir.path().join("projects");
    fs::create_dir_all(&projects_dir)?;

    let now = chrono::Utc::now().timestamp_millis();

    let conversations: Vec<(&str, &str, i64, &str, Option<&str>)> = vec![
        // Web/React conversations
        (
            "-Users-demo-react-app",
            "a1b2c3d4-e5f6-7890-abcd-ef1234567890",
            now - 3600000,
            "/Users/demo/react-app",
            Some("Created a TypeScript React Button component"),
        ),
        (
            "-Users-demo-react-app",
            "b2c3d4e5-f6a7-8901-bcde-f23456789012",
            now - 7200000,
            "/Users/demo/react-app",
            Some("Fixed useState hook infinite loop"),
        ),
        (
            "-Users-demo-nextjs-site",
            "c3d4e5f6-a7b8-9012-cdef-345678901234",
            now - 10800000,
            "/Users/demo/nextjs-site",
            Some("Set up Next.js 14 app router with server components"),
        ),
        (
            "-Users-demo-nextjs-site",
            "d4e5f6a7-b8c9-0123-def4-456789012345",
            now - 14400000,
            "/Users/demo/nextjs-site",
            Some("Debugged hydration mismatch in Next.js"),
        ),
        (
            "-Users-demo-vue-app",
            "e5f6a7b8-c9d0-1234-ef56-789012345678",
            now - 18000000,
            "/Users/demo/vue-app",
            Some("Migrated from Vue 2 to Vue 3 Composition API"),
        ),
        (
            "-Users-demo-svelte-kit",
            "f6a7b8c9-d0e1-2345-f678-901234567890",
            now - 21600000,
            "/Users/demo/svelte-kit",
            Some("Built SvelteKit form with validation"),
        ),
        // Rust conversations
        (
            "-Users-demo-rust-cli",
            "a7b8c9d0-e1f2-3456-789a-bcdef0123456",
            now - 86400000 * 2,
            "/Users/demo/rust-cli",
            Some("Improved error handling in Rust code using Result types"),
        ),
        (
            "-Users-demo-rust-cli",
            "b8c9d0e1-f2a3-4567-89ab-cdef01234567",
            now - 86400000 * 2 - 3600000,
            "/Users/demo/rust-cli",
            Some("Added clap for CLI argument parsing"),
        ),
        (
            "-Users-demo-tokio-async",
            "c9d0e1f2-a3b4-5678-9abc-def012345678",
            now - 86400000 * 3,
            "/Users/demo/tokio-async",
            Some("Implemented async HTTP server with tokio"),
        ),
        (
            "-Users-demo-tokio-async",
            "d0e1f2a3-b4c5-6789-abcd-ef0123456789",
            now - 86400000 * 3 - 7200000,
            "/Users/demo/tokio-async",
            Some("Fixed deadlock in tokio spawn_blocking"),
        ),
        (
            "-Users-demo-serde-json",
            "e1f2a3b4-c5d6-789a-bcde-f01234567890",
            now - 86400000 * 4,
            "/Users/demo/serde-json",
            Some("Parsed JSON with serde and custom deserializer"),
        ),
        // Python conversations
        (
            "-Users-demo-fastapi-backend",
            "f2a3b4c5-d6e7-89ab-cdef-012345678901",
            now - 86400000,
            "/Users/demo/fastapi-backend",
            Some("Created FastAPI endpoint with Pydantic validation"),
        ),
        (
            "-Users-demo-fastapi-backend",
            "a3b4c5d6-e7f8-9abc-def0-123456789012",
            now - 86400000 - 1800000,
            "/Users/demo/fastapi-backend",
            Some("Added async database queries with SQLAlchemy"),
        ),
        (
            "-Users-demo-pandas-analysis",
            "b4c5d6e7-f8a9-bcde-f012-345678901234",
            now - 86400000 * 3,
            "/Users/demo/pandas-analysis",
            Some("Processed CSV data using pandas for filtering and aggregation"),
        ),
        (
            "-Users-demo-pandas-analysis",
            "c5d6e7f8-a9b0-cdef-0123-456789012345",
            now - 86400000 * 3 - 3600000,
            "/Users/demo/pandas-analysis",
            Some("Created pivot table and groupby aggregations"),
        ),
        (
            "-Users-demo-django-cms",
            "d6e7f8a9-b0c1-def0-1234-567890123456",
            now - 86400000 * 5,
            "/Users/demo/django-cms",
            Some("Built Django admin interface for content management"),
        ),
        (
            "-Users-demo-django-cms",
            "e7f8a9b0-c1d2-ef01-2345-678901234567",
            now - 86400000 * 5 - 7200000,
            "/Users/demo/django-cms",
            Some("Fixed N+1 query problem with select_related"),
        ),
        // JavaScript/Node conversations
        (
            "-Users-demo-node-api",
            "f8a9b0c1-d2e3-f012-3456-789012345678",
            now - 86400000 * 2,
            "/Users/demo/node-api",
            Some("Implemented API data fetching with comprehensive error handling"),
        ),
        (
            "-Users-demo-node-api",
            "a9b0c1d2-e3f4-0123-4567-890123456789",
            now - 86400000 * 2 - 5400000,
            "/Users/demo/node-api",
            Some("Added Express middleware for request logging"),
        ),
        (
            "-Users-demo-webpack-config",
            "b0c1d2e3-f4a5-1234-5678-901234567890",
            now - 86400000 * 6,
            "/Users/demo/webpack-config",
            Some("Configured webpack 5 with code splitting"),
        ),
        (
            "-Users-demo-webpack-config",
            "c1d2e3f4-a5b6-2345-6789-012345678901",
            now - 86400000 * 6 - 10800000,
            "/Users/demo/webpack-config",
            Some("Fixed 'Module not found' errors in webpack build"),
        ),
        (
            "-Users-demo-typescript-lib",
            "d2e3f4a5-b6c7-3456-7890-123456789012",
            now - 86400000 * 4,
            "/Users/demo/typescript-lib",
            Some("Created TypeScript library with proper type exports"),
        ),
        // Go conversations
        (
            "-Users-demo-go-microservice",
            "e3f4a5b6-c7d8-4567-8901-234567890123",
            now - 86400000 * 7,
            "/Users/demo/go-microservice",
            Some("Built Go microservice with gin router"),
        ),
        (
            "-Users-demo-go-microservice",
            "f4a5b6c7-d8e9-5678-9012-345678901234",
            now - 86400000 * 7 - 14400000,
            "/Users/demo/go-microservice",
            Some("Implemented graceful shutdown with context cancellation"),
        ),
        (
            "-Users-demo-goroutines",
            "a5b6c7d8-e9f0-6789-0123-456789012345",
            now - 86400000 * 8,
            "/Users/demo/goroutines",
            Some("Fixed race condition in goroutine pool"),
        ),
        // Database/SQL conversations
        (
            "-Users-demo-postgres-optimization",
            "b6c7d8e9-f0a1-7890-1234-567890123456",
            now - 86400000 * 5,
            "/Users/demo/postgres-optimization",
            Some("Optimized SQL queries with indexing strategies"),
        ),
        (
            "-Users-demo-postgres-optimization",
            "c7d8e9f0-a1b2-8901-2345-678901234567",
            now - 86400000 * 5 - 1800000,
            "/Users/demo/postgres-optimization",
            Some("Added EXPLAIN ANALYZE to slow query investigation"),
        ),
        (
            "-Users-demo-redis-cache",
            "d8e9f0a1-b2c3-9012-3456-789012345678",
            now - 86400000 * 4,
            "/Users/demo/redis-cache",
            Some("Implemented Redis caching layer for API responses"),
        ),
        (
            "-Users-demo-mongodb-aggregation",
            "e9f0a1b2-c3d4-0123-4567-890123456789",
            now - 86400000 * 6,
            "/Users/demo/mongodb-aggregation",
            Some("Created MongoDB aggregation pipeline for analytics"),
        ),
        // DevOps/Infrastructure
        (
            "-Users-demo-docker-compose",
            "f0a1b2c3-d4e5-1234-5678-901234567890",
            now - 86400000 * 9,
            "/Users/demo/docker-compose",
            Some("Set up docker-compose with postgres and redis services"),
        ),
        (
            "-Users-demo-k8s-deployment",
            "a1b2c3d4-e5f6-2345-6789-012345678901",
            now - 86400000 * 10,
            "/Users/demo/k8s-deployment",
            Some("Created Kubernetes deployment YAML with health checks"),
        ),
        (
            "-Users-demo-ci-cd-github",
            "b2c3d4e5-f6a7-3456-7890-123456789012",
            now - 86400000 * 11,
            "/Users/demo/ci-cd-github",
            Some("Configured GitHub Actions workflow for CI/CD"),
        ),
        (
            "-Users-demo-terraform-aws",
            "c3d4e5f6-a7b8-4567-8901-234567890123",
            now - 86400000 * 12,
            "/Users/demo/terraform-aws",
            Some("Provisioned AWS infrastructure with Terraform"),
        ),
        // Mobile
        (
            "-Users-demo-react-native",
            "d4e5f6a7-b8c9-5678-9012-345678901234",
            now - 86400000 * 13,
            "/Users/demo/react-native",
            Some("Built React Native navigation with React Navigation"),
        ),
        (
            "-Users-demo-swiftui-app",
            "e5f6a7b8-c9d0-6789-0123-456789012345",
            now - 86400000 * 14,
            "/Users/demo/swiftui-app",
            Some("Created SwiftUI view with Combine for state management"),
        ),
        (
            "-Users-demo-kotlin-android",
            "f6a7b8c9-d0e1-7890-1234-567890123456",
            now - 86400000 * 15,
            "/Users/demo/kotlin-android",
            Some("Implemented RecyclerView adapter with DiffUtil"),
        ),
        // Testing
        (
            "-Users-demo-jest-tests",
            "a7b8c9d0-e1f2-8901-2345-678901234567",
            now - 86400000 * 16,
            "/Users/demo/jest-tests",
            Some("Wrote Jest unit tests with mocking"),
        ),
        (
            "-Users-demo-pytest-fixtures",
            "b8c9d0e1-f2a3-9012-3456-789012345678",
            now - 86400000 * 17,
            "/Users/demo/pytest-fixtures",
            Some("Created pytest fixtures for database testing"),
        ),
        (
            "-Users-demo-rust-tests",
            "c9d0e1f2-a3b4-0123-4567-890123456789",
            now - 86400000 * 18,
            "/Users/demo/rust-tests",
            Some("Added property-based tests with proptest"),
        ),
        // More diverse topics
        (
            "-Users-demo-graphql-api",
            "d0e1f2a3-b4c5-1234-5678-901234567890",
            now - 86400000 * 19,
            "/Users/demo/graphql-api",
            Some("Built GraphQL API with Apollo Server"),
        ),
        (
            "-Users-demo-websocket-chat",
            "e1f2a3b4-c5d6-2345-6789-012345678901",
            now - 86400000 * 20,
            "/Users/demo/websocket-chat",
            Some("Implemented WebSocket chat with Socket.io"),
        ),
        (
            "-Users-demo-elasticsearch",
            "f2a3b4c5-d6e7-3456-7890-123456789012",
            now - 86400000 * 21,
            "/Users/demo/elasticsearch",
            Some("Set up Elasticsearch indexing with proper mappings"),
        ),
        (
            "-Users-demo-rabbitmq-worker",
            "a3b4c5d6-e7f8-4567-8901-234567890123",
            now - 86400000 * 22,
            "/Users/demo/rabbitmq-worker",
            Some("Created RabbitMQ worker with retry logic"),
        ),
        (
            "-Users-demo-prometheus-metrics",
            "b4c5d6e7-f8a9-5678-9012-345678901234",
            now - 86400000 * 23,
            "/Users/demo/prometheus-metrics",
            Some("Added Prometheus metrics to Go service"),
        ),
        (
            "-Users-demo-grafana-dashboard",
            "c5d6e7f8-a9b0-6789-0123-456789012345",
            now - 86400000 * 24,
            "/Users/demo/grafana-dashboard",
            Some("Created Grafana dashboard for monitoring"),
        ),
        (
            "-Users-demo-nginx-config",
            "d6e7f8a9-b0c1-7890-1234-567890123456",
            now - 86400000 * 25,
            "/Users/demo/nginx-config",
            Some("Configured nginx reverse proxy with SSL"),
        ),
        (
            "-Users-demo-certbot-ssl",
            "e7f8a9b0-c1d2-8901-2345-678901234567",
            now - 86400000 * 26,
            "/Users/demo/certbot-ssl",
            Some("Set up Let's Encrypt SSL with certbot"),
        ),
        (
            "-Users-demo-git-hooks",
            "f8a9b0c1-d2e3-9012-3456-789012345678",
            now - 86400000 * 27,
            "/Users/demo/git-hooks",
            Some("Created pre-commit hooks with husky"),
        ),
        (
            "-Users-demo-eslint-config",
            "a9b0c1d2-e3f4-0123-4567-890123456789",
            now - 86400000 * 28,
            "/Users/demo/eslint-config",
            Some("Configured ESLint with TypeScript rules"),
        ),
        (
            "-Users-demo-prettier-format",
            "b0c1d2e3-f4a5-1234-5678-901234567890",
            now - 86400000 * 29,
            "/Users/demo/prettier-format",
            Some("Set up Prettier for code formatting"),
        ),
    ];

    for (proj_dir, id, timestamp, cwd, summary) in conversations {
        let proj_path = projects_dir.join(proj_dir);
        fs::create_dir_all(&proj_path)?;
        let file_path = proj_path.join(format!("{}.jsonl", id));
        let mut file = fs::File::create(&file_path)?;

        let (user_msg, assistant_msg) = match proj_dir {
            s if s.contains("react") => (
                "Why is my React component re-rendering 47 times?",
                "Ah, the classic 'infinite re-render' problem! You're probably updating state in render. Here's the fix:\n\n```tsx\n// ❌ Don't do this\nfunction Component() {\n  const [count, setCount] = useState(0);\n  setCount(count + 1); // This causes infinite loop!\n  return <div>{count}</div>;\n}\n\n// ✅ Do this instead\nfunction Component() {\n  const [count, setCount] = useState(0);\n  useEffect(() => {\n    setCount(prev => prev + 1);\n  }, []); // Only run once\n  return <div>{count}</div>;\n}\n```"
            ),
            s if s.contains("nextjs") => (
                "My Next.js page is showing 'use client' errors everywhere",
                "The 'use client' directive is required when using hooks or browser APIs. Make sure you have it at the top:\n\n```tsx\n'use client';\n\nimport { useState } from 'react';\n\nexport default function Page() {\n  const [state, setState] = useState(0);\n  return <div>{state}</div>;\n}\n```\n\nServer components can't use hooks - that's the trade-off for server-side rendering!"
            ),
            s if s.contains("rust") => (
                "The borrow checker is being mean to me again",
                "The borrow checker is just trying to prevent memory safety bugs! Here's a common pattern:\n\n```rust\n// ❌ This won't compile\nlet mut vec = vec![1, 2, 3];\nlet first = &vec[0];\nvec.push(4); // Error: cannot borrow as mutable\n\n// ✅ Do this instead\nlet mut vec = vec![1, 2, 3];\nlet first = vec[0]; // Copy the value\nvec.push(4); // Now this works!\n```\n\nRemember: Rust's ownership system prevents data races at compile time!"
            ),
            s if s.contains("tokio") => (
                "My tokio tasks are spawning but never completing",
                "Check your `.await` calls! Tokio tasks run concurrently, but you need to await them:\n\n```rust\n// ❌ This spawns but doesn't wait\ntokio::spawn(async {\n    do_work().await;\n});\n\n// ✅ Store the handle and await it\nlet handle = tokio::spawn(async {\n    do_work().await;\n});\nhandle.await?;\n```"
            ),
            s if s.contains("fastapi") => (
                "FastAPI is returning 422 validation errors",
                "Pydantic is strict about types! Make sure your request body matches your model:\n\n```python\nfrom pydantic import BaseModel\n\nclass User(BaseModel):\n    name: str\n    age: int\n\n@app.post(\"/users\")\nasync def create_user(user: User):\n    return user\n```\n\nSend `{\"name\": \"Alice\", \"age\": 30}` not `{\"name\": \"Alice\", \"age\": \"30\"}` - age must be an int!"
            ),
            s if s.contains("pandas") => (
                "Pandas is giving me SettingWithCopyWarning again",
                "The classic pandas gotcha! Use `.copy()` or `.loc`:\n\n```python\n# ❌ This triggers warning\ndf[df['age'] > 18]['name'] = 'Adult'\n\n# ✅ Do this instead\ndf.loc[df['age'] > 18, 'name'] = 'Adult'\n# or\ndf_filtered = df[df['age'] > 18].copy()\ndf_filtered['name'] = 'Adult'\n```"
            ),
            s if s.contains("docker") => (
                "Docker build is taking forever",
                "Optimize your Dockerfile with multi-stage builds and layer caching:\n\n```dockerfile\n# Use specific tags, not 'latest'\nFROM node:20-alpine AS builder\nWORKDIR /app\nCOPY package*.json ./\nRUN npm ci --only=production\nCOPY . .\nRUN npm run build\n\nFROM node:20-alpine\nWORKDIR /app\nCOPY --from=builder /app/dist ./dist\nCOPY --from=builder /app/node_modules ./node_modules\nCMD [\"node\", \"dist/index.js\"]\n```\n\nLayer caching means unchanged dependencies won't rebuild!"
            ),
            s if s.contains("k8s") => (
                "My Kubernetes pod keeps crashing",
                "Check your resource limits and health checks:\n\n```yaml\nresources:\n  requests:\n    memory: \"128Mi\"\n    cpu: \"100m\"\n  limits:\n    memory: \"256Mi\"\n    cpu: \"200m\"\nlivenessProbe:\n  httpGet:\n    path: /health\n    port: 8080\n  initialDelaySeconds: 30\n```\n\nOOMKilled means you need more memory limits!"
            ),
            s if s.contains("webpack") => (
                "Webpack bundle size is 5MB, help!",
                "Use code splitting and analyze your bundle:\n\n```js\n// Dynamic imports for code splitting\nconst Component = lazy(() => import('./Component'));\n\n// Analyze bundle\nnpm install --save-dev webpack-bundle-analyzer\n```\n\nCheck what's actually in that bundle - you might be importing entire libraries!"
            ),
            s if s.contains("postgres") => (
                "My SQL query takes 30 seconds",
                "Add indexes and use EXPLAIN ANALYZE:\n\n```sql\n-- See what's slow\nEXPLAIN ANALYZE SELECT * FROM users WHERE email = 'test@example.com';\n\n-- Add index\nCREATE INDEX idx_users_email ON users(email);\n\n-- Avoid SELECT *\nSELECT id, name FROM users WHERE email = 'test@example.com';\n```"
            ),
            s if s.contains("redis") => (
                "Redis cache isn't working",
                "Check TTL and serialization:\n\n```python\nimport redis\nimport json\n\nr = redis.Redis()\n# Set with expiration\nr.setex('key', 3600, json.dumps(data))\n# Get\ncached = json.loads(r.get('key'))\n```\n\nMake sure you're setting TTLs or your cache will grow forever!"
            ),
            s if s.contains("graphql") => (
                "GraphQL N+1 query problem",
                "Use DataLoader to batch queries:\n\n```js\nconst DataLoader = require('dataloader');\nconst userLoader = new DataLoader(async (ids) => {\n  const users = await db.users.findByIds(ids);\n  return ids.map(id => users.find(u => u.id === id));\n});\n```\n\nThis batches multiple user fetches into one query!"
            ),
            s if s.contains("websocket") => (
                "WebSocket keeps disconnecting",
                "Add reconnection logic and heartbeat:\n\n```js\nconst ws = new WebSocket('ws://localhost:8080');\nws.onclose = () => {\n  setTimeout(() => {\n    // Reconnect\n    connectWebSocket();\n  }, 1000);\n};\n\n// Heartbeat\nsetInterval(() => ws.send('ping'), 30000);\n```"
            ),
            s if s.contains("eslint") => (
                "ESLint is complaining about everything",
                "Configure it properly in `.eslintrc.js`:\n\n```js\nmodule.exports = {\n  extends: ['eslint:recommended', 'plugin:@typescript-eslint/recommended'],\n  rules: {\n    '@typescript-eslint/no-explicit-any': 'warn',\n    'no-console': 'off', // Or 'warn' for production\n  },\n};\n```\n\nYou can disable specific rules per line with `// eslint-disable-next-line`"
            ),
            _ => (
                "How do I fix this bug?",
                "Let me help you debug this. Can you share the error message and stack trace?"
            ),
        };

        let user_line = serde_json::json!({
            "type": "user",
            "message": {
                "role": "user",
                "content": user_msg,
            },
            "timestamp": timestamp,
            "cwd": cwd,
        });
        writeln!(file, "{}", user_line)?;

        let assistant_line = serde_json::json!({
            "type": "assistant",
            "message": {
                "role": "assistant",
                "content": [{
                    "type": "text",
                    "text": assistant_msg,
                }],
            },
            "timestamp": timestamp + 2000,
        });
        writeln!(file, "{}", assistant_line)?;

        if let Some(summary) = summary {
            let summary_line = serde_json::json!({
                "type": "summary",
                "summary": summary,
            });
            writeln!(file, "{}", summary_line)?;
        }
    }

    Ok((temp_dir, projects_dir))
}
