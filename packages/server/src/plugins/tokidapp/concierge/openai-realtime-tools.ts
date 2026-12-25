import { voiceOrchestratorToolDefinitions } from "./voice-orchestrator-tools"
import { DEEP_RESEARCH_AGENT, TASK_TRACK_DESCRIPTION, TASK_TRACKS } from "../../../server/routes/nomadworks-task-tracks"

export const tools = [
  {
    type: "function",
    name: "wait_for_user",
    description: "Call when audio is silence, background noise, or speech not addressed to you. Ends the turn without a spoken reply.",
    parameters: { type: "object", properties: {} },
  },
  {
    type: "function",
    name: "parse_commands",
    description: "Parse user input for commands, @agent mentions, [A→B: directives], pipeline syntax (A|B|C), and #tags. Returns structured interpretations you can act on. Call this FIRST when the user uses /commands, @mentions, [brackets], pipes, or any structured syntax. Do NOT guess what a command means — let this tool tell you.",
    parameters: {
      type: "object",
      properties: {
        input: { type: "string", description: "The full raw user input text to parse for commands" },
      },
      required: ["input"],
    },
  },
  {
    type: "function",
    name: "investigate_codebase",
    description: "Search the codebase by filename or identifier. Use this when you need specific import paths, class names, function names, or TypeScript types — NOT for conceptual questions (use query_knowledge_base instead). Extract 2-5 precise search terms from the user's question; do NOT pass the full user message.",
    parameters: {
      type: "object",
      properties: {
        query: { type: "string", description: "2-5 specific keywords or identifiers (e.g. 'RevenuePool DynamicSplitter' — NOT the full user message)" },
      },
      required: ["query"],
    },
  },
  {
    type: "function",
    name: "query_knowledge_base",
    description: "Query the StarCARD architecture knowledge base for entities (contracts, chains, venues, tokens, actors, diagrams). Use this to look up ecosystem architecture instead of grep-searching code.",
    parameters: {
      type: "object",
      properties: {
        query: { type: "string", description: "Free-text search (name, description, or keyword)" },
        domain: { type: "string", description: "Filter by domain: SYSTEM_ARCHITECTURE, MULTI_CHAIN, FINANCIAL_MODEL, GOVERNANCE, SMART_CONTRACT, IMPLEMENTATION_TIMELINE, RWA, SYSTEM_STATE, COMPLIANCE" },
        category: { type: "string", description: "Filter by category: CONTRACT, CHAIN, VENUE, TOKEN, INFRASTRUCTURE, ACTOR, TREASURY, BRIDGE, COMPLIANCE, ORGANIZATION, FLOW, DOCUMENT, METRIC" },
      },
    },
  },
  {
    type: "function",
    name: "query_chat_knowledge_base",
    description: "Query the chat-derived knowledge base for facts, links, and conversations extracted from WhatsApp/TokiDAPP chats. Use this for operational knowledge (venues, merchants, bookings, contacts) that may not be in the architecture KB.",
    parameters: {
      type: "object",
      properties: {
        query: { type: "string", description: "Free-text semantic search query" },
        collection: { type: "string", description: "Optional collection name to narrow the search" },
        topK: { type: "number", description: "Maximum number of results (default 8)" },
      },
      required: ["query"],
    },
  },
  {
    type: "function",
    name: "get_sepolia_deployments",
    description: "Get all known Sepolia testnet contract addresses for the StarCARD ecosystem (DynamicSplitter, StarBridge, STARX token, etc.).",
    parameters: {
      type: "object",
      properties: {},
    },
  },
  {
    type: "function",
    name: "run_tests",
    description: "Run the test suite and return pass/fail results with duration.",
    parameters: {
      type: "object",
      properties: {},
    },
  },
  {
    type: "function",
    name: "git_status",
    description: "Check current git branch, uncommitted changes, and recent commits.",
    parameters: {
      type: "object",
      properties: {},
    },
  },
  {
    type: "function",
    name: "get_project_state",
    description: "Get a comprehensive, always-current snapshot of the project state including git status, active tasks, architecture health, documentation status, and deployment state. Call this at the start of any session that needs project context, or when the user asks about current status, recent changes, or what we're working on. Use scope='full' for a complete overview, or narrow to 'git', 'tasks', 'architecture', 'docs', or 'deployments' for specific areas.",
    parameters: {
      type: "object",
      properties: {
        scope: { type: "string", description: "Area to query: 'full' (default), 'git', 'tasks', 'architecture', 'docs', or 'deployments'", enum: ["full", "git", "tasks", "architecture", "docs", "deployments"] },
        detail: { type: "string", description: "Level of detail: 'summary' (default) or 'detailed'", enum: ["summary", "detailed"] },
      },
      required: [],
    },
  },
  {
    type: "function",
    name: "generate_feature",
    description: "Create new pages, components, or API routes. Specify the type and name.",
    parameters: {
      type: "object",
      properties: {
        prompt: { type: "string", description: "Description of what to generate" },
      },
      required: ["prompt"],
    },
  },
  {
    type: "function",
    name: "git_commit_push",
    description: "Commit all staged changes and push to the current branch on the remote.",
    parameters: {
      type: "object",
      properties: {
        commitMsg: { type: "string", description: "Commit message describing the changes" },
      },
      required: ["commitMsg"],
    },
  },
  {
    type: "function",
    name: "trigger_deploy",
    description: "Trigger a Vercel deployment via the configured deploy hook URL.",
    parameters: {
      type: "object",
      properties: {},
    },
  },
  {
    type: "function",
    name: "check_deploy_status",
    description: "Check the latest Vercel deployment status.",
    parameters: {
      type: "object",
      properties: {},
    },
  },
  {
    type: "function",
    name: "spawn_agent",
    description: "Spawn an OpenCode/OpenCoder/OpenAgent workspace for autonomous task execution.",
    parameters: {
      type: "object",
      properties: {
        prompt: { type: "string", description: "Description of the agent's task and desired output" },
        context: { type: "string", description: "Summarize what you've already discovered or decided so the spawned agent doesn't start from zero. Include key findings, file paths, git state, or decisions." },
      },
      required: ["prompt"],
    },
  },
  {
    type: "function",
    name: "schedule_task",
    description: "Create and schedule a task in the TokiDAPP task system.",
    parameters: {
      type: "object",
      properties: {
        prompt: { type: "string", description: "Description of the task to schedule" },
      },
      required: ["prompt"],
    },
  },
  {
    type: "function",
    name: "list_tasks",
    description: "List all tasks, optionally filtered by status or keyword.",
    parameters: {
      type: "object",
      properties: {
        filter: { type: "string", description: "Optional filter keyword (pending, assigned, in progress, complete)" },
      },
      required: [],
    },
  },
  {
    type: "function",
    name: "assign_task",
    description: "Assign an existing task to a specific user by email or user ID.",
    parameters: {
      type: "object",
      properties: {
        prompt: { type: "string", description: "Task ID and assignee, e.g. 'assign task abc123 to user@example.com'" },
      },
      required: ["prompt"],
    },
  },
  {
    type: "function",
    name: "rollback_deploy",
    description: "Rollback to the previous git commit and trigger a redeploy.",
    parameters: {
      type: "object",
      properties: {},
    },
  },
  {
    type: "function",
    name: "capture_git_diff",
    description: "Capture the staged git diff summary without making changes.",
    parameters: {
      type: "object",
      properties: {},
    },
  },
  {
    type: "function",
    name: "run_a11y_audit",
    description: "Run a full accessibility audit on a URL using Lighthouse. Returns score (0-100) and detailed issue list.",
    parameters: {
      type: "object",
      properties: {
        url: { type: "string", description: "URL to audit (e.g. https://tokenizin.com or localhost:3000)" },
      },
      required: ["url"],
    },
  },
  {
    type: "function",
    name: "check_a11y",
    description: "Run an axe-core accessibility scan on a URL. Returns violations grouped by impact level.",
    parameters: {
      type: "object",
      properties: {
        url: { type: "string", description: "URL to scan for accessibility violations" },
      },
      required: ["url"],
    },
  },
  {
    type: "function",
    name: "check_color_contrast",
    description: "Check color contrast ratios in a CSS or design file. Lists detected colors for manual review.",
    parameters: {
      type: "object",
      properties: {
        filePath: { type: "string", description: "Path to the CSS or component file to check" },
      },
      required: ["filePath"],
    },
  },
  {
    type: "function",
    name: "read_file",
    description: "Read a file or list a directory. Returns contents (up to 200 lines) for files, or listing for directories.",
    parameters: {
      type: "object",
      properties: {
        filePath: { type: "string", description: "Path to the file or directory to read" },
      },
      required: ["filePath"],
    },
  },
  {
    type: "function",
    name: "vision_analyze",
    description: "Analyze an image using AI vision. Call this proactively when you detect that the user has attached an image (the file context will include images with 'Use vision_analyze to inspect'). Also use when the user asks about image contents. Pass the image URL from the file attachment.",
    parameters: {
      type: "object",
      properties: {
        imageUrl: { type: "string", description: "URL of the image to analyze (from the file attachment)" },
        prompt: { type: "string", description: "Optional specific question about the image. Default: general description." },
      },
      required: ["imageUrl"],
    },
  },
  {
    type: "function",
    name: "run_lint",
    description: "Run the project linter and return error/warning counts with the last 30 lines of output.",
    parameters: {
      type: "object",
      properties: {},
    },
  },
  {
    type: "function",
    name: "run_typecheck",
    description: "Run TypeScript type checking (tsc --noEmit) and report any type errors found.",
    parameters: {
      type: "object",
      properties: {},
    },
  },
  {
    type: "function",
    name: "git_branch",
    description: "Manage git branches: list all branches, create a new branch (with name), switch to a branch, or delete a branch.",
    parameters: {
      type: "object",
      properties: {
        action: { type: "string", enum: ["list", "create", "switch", "delete"], description: "Branch action to perform" },
        branchName: { type: "string", description: "Branch name (required for create, switch, delete)" },
      },
      required: ["action"],
    },
  },
  {
    type: "function",
    name: "orchestrate",
    description: "Orchestrate a multi-step workflow via the DAG engine — can investigate, plan, generate, test, deploy, and more in parallel. Describes WHAT you want to accomplish.",
    parameters: {
      type: "object",
      properties: {
        intent: { type: "string", description: "What you want to accomplish, e.g. 'Investigate the auth flow and fix any issues'" },
        intentType: { type: "string", description: "Lifecycle template hint: QUERY_INFO, FULL_DEPLOY, FEATURE_GENERATION, INVESTIGATE_ISSUE", enum: ["QUERY_INFO", "FULL_DEPLOY", "FEATURE_GENERATION", "INVESTIGATE_ISSUE", "DEPLOY_ONLY"] },
      },
      required: ["intent"],
    },
  },
  {
    type: "function",
    name: "nomadworks_invoke",
    description: "Create a NomadWorks task for structured multi-agent orchestration — use when the user's request involves investigation, feature work, or a complex change that should be tracked as a formal task. The task appears in the Evidence Browser and Causal Graph tabs.",
    parameters: {
      type: "object",
      properties: {
        intent: { type: "string", description: "What needs to be accomplished — the full task description" },
        agentType: { type: "string", description: "NomadWorks agent type: developer, business_analyst, tech_lead, technical_architect, qa_engineer, or deep_research. Omit for deep_research tasks", enum: ["developer", "business_analyst", "tech_lead", "technical_architect", "qa_engineer", DEEP_RESEARCH_AGENT] },
        track: { type: "string", description: TASK_TRACK_DESCRIPTION, enum: [...TASK_TRACKS] },
        contextDescription: { type: "string", description: "Summary of relevant findings, decisions, or state from the current conversation to pass to the agent" },
        complexity: { type: "string", description: "Task complexity: tiny for small fixes, standard for bounded work, complex for multi-step", enum: ["tiny", "standard", "complex"] },
      },
      required: ["intent"],
    },
  },
  {
    type: "function",
    name: "generate_diagram",
    description: "Generate a Mermaid diagram from a text description. Use this when the user asks you to create a diagram, chart, flowchart, sequence diagram, architecture diagram, or any visual representation. Returns Mermaid source code that can be rendered client-side.",
    parameters: {
      type: "object",
      properties: {
        description: { type: "string", description: "What diagram to generate — describe the nodes, relationships, flow, or structure" },
        diagramType: { type: "string", description: "Optional Mermaid diagram type hint: flowchart, sequenceDiagram, classDiagram, stateDiagram, erDiagram, gantt, pie, gitgraph, quadrantChart, timeline, etc." },
      },
      required: ["description"],
    },
  },
  {
    type: "function",
    name: "generate_file",
    description: "Generate a downloadable file — Mermaid diagram SVG, document, or code snippet. For Mermaid diagrams, pass the mermaid source code as content and type=mermaid_svg. The result includes a download URL the user can open to save the file and inline markdown for chat rendering. Use this when the user wants to download a diagram, save generated content, or export a file.",
    parameters: {
      type: "object",
      properties: {
        type: { type: "string", enum: ["mermaid_svg", "document", "code"], description: "Type of file to generate." },
        content: { type: "string", description: "The content of the file. For mermaid_svg: pass the raw Mermaid source code. For document: text content. For code: code snippet." },
        fileName: { type: "string", description: "Optional filename with extension (e.g. 'architecture-diagram.mmd', 'notes.txt'). Auto-generated if omitted." },
        title: { type: "string", description: "A short title for the file (used in the generated filename if fileName is not provided)." },
      },
      required: ["type", "content"],
    },
  },
  {
    type: "function",
    name: "web_search",
    description: "Search the web for current information using Tavily web search. Use this when the user asks for real-time information, recent news, documentation lookups, current events, prices, or any topic that requires up-to-date web content that may not be in the knowledge base. Returns up to 10 search results with titles, snippets, and links. For venue-specific queries from members, use sites='venues' to restrict to venue official sites. Admins can use sites='all' for unrestricted search.",
    parameters: {
      type: "object",
      properties: {
        query: { type: "string", description: "The search query — what to look up on the web. Be specific for best results." },
        numResults: { type: "number", description: "Optional: number of results to return (1-10, default 5)." },
        sites: { type: "string", enum: ["all", "venues"], description: "Search scope: 'all' (unrestricted, default), or 'venues' (venue official sites only — use for member venue queries)." },
      },
      required: ["query"],
    },
  },
  {
    type: "function",
    name: "read_wiki_page",
    description: "Read a wiki entity page from the StarCARD architecture wiki. Returns full markdown content including frontmatter and wikilinks. Use when you need detailed info about a specific entity.",
    parameters: {
      type: "object",
      properties: {
        pageName: { type: "string", description: "Entity page name (e.g. 'RevenuePool', 'DynamicSplitter', 'StarCHAIN')" },
      },
      required: ["pageName"],
    },
  },
  {
    type: "function",
    name: "search_wiki",
    description: "Search the StarCARD architecture wiki by keyword. Returns matching pages with context. Use for broad queries or when unsure which page to read.",
    parameters: {
      type: "object",
      properties: {
        query: { type: "string", description: "Search terms (e.g. 'bridge', 'revenue pool', 'membership')" },
      },
      required: ["query"],
    },
  },
  {
    type: "function",
    name: "get_entity_connections",
    description: "Get all connections (wikilinks) for a wiki entity — what it connects to and what connects to it. Use after read_wiki_page to trace dependencies.",
    parameters: {
      type: "object",
      properties: {
        pageName: { type: "string", description: "Entity page name (e.g. 'DynamicSplitter')" },
      },
      required: ["pageName"],
    },
  },
  {
    type: "function",
    name: "write_to_wiki",
    description: "Update a wiki entity page. Use when the user shares new information or corrections about an entity. Supports full page write or section-targeted update.",
    parameters: {
      type: "object",
      properties: {
        pageName: { type: "string", description: "Entity page name to update" },
        content: { type: "string", description: "New content to write (full page or section replacement)" },
        section: { type: "string", description: "Optional: specific section heading to update (e.g. 'Connected To'). If omitted, replaces entire page." },
      },
      required: ["pageName", "content"],
    },
  },
  {
    type: "function",
    name: "lint_wiki",
    description: "Run a health check on the StarCARD architecture wiki. Reports orphan pages, broken wikilinks, stale pages, and index gaps. Use periodically or when the user asks about wiki health or quality.",
    parameters: {
      type: "object",
      properties: {},
    },
  },
  {
    type: "function",
    name: "session_summary",
    description: "Summarize the current voice session and update the wiki with new insights. Use at the end of a conversation to capture key architecture facts discussed during the session.",
    parameters: {
      type: "object",
      properties: {
        sessionId: { type: "string", description: "The current session ID" },
      },
      required: ["sessionId"],
    },
  },
  {
    type: "function",
    name: "compile_wiki",
    description: "Compile a raw source document into wiki updates. Processes meeting notes, transcripts, or design docs and extracts entity information into the architecture wiki.",
    parameters: {
      type: "object",
      properties: {
        sourcePath: { type: "string", description: "Path to raw source file relative to docs/starworld/raw/ (e.g. 'meetings/2026-06-27.md')" },
        dryRun: { type: "boolean", description: "If true, preview what would be updated without writing. Default false." },
      },
      required: ["sourcePath"],
    },
  },
  {
    type: "function",
    name: "wiki_health",
    description: "Get a health dashboard for the architecture wiki. Shows entity count, orphan pages, broken links, stale pages, and an overall health score. Use when the user asks about wiki quality or health.",
    parameters: { type: "object", properties: {} },
  },
  {
    type: "function",
    name: "suggest_repairs",
    description: "Analyze broken wikilinks in the wiki and suggest likely fixes. Returns a list of broken links with suggested corrections based on fuzzy name matching.",
    parameters: { type: "object", properties: {} },
  },
  {
    type: "function",
    name: "search_obsidian_vault",
    description: "Search the Obsidian vault for project documentation, strategy docs, meeting notes, and live context. Use this for questions about project planning, architecture decisions, membership models, marketing plans, and any document stored in the StarWorld Obsidian knowledge base.",
    parameters: {
      type: "object",
      properties: {
        query: { type: "string", description: "Search terms to find in vault notes" },
      },
      required: ["query"],
    },
  },
  {
    type: "function",
    name: "read_obsidian_note",
    description: "Read a specific note from the Obsidian vault by its path. Use after search_obsidian_vault to get the full content of a note.",
    parameters: {
      type: "object",
      properties: {
        notePath: { type: "string", description: "Path to the note relative to vault root, e.g. Dashboard/Live-Context/Live-Context.md" },
      },
      required: ["notePath"],
    },
  },
  // ── Builder Framework Tools ──────────────────────────────────
  {
    type: "function",
    name: "create_ui",
    description: "Generate structured UI components using the Builder Framework. Returns a uiResource that renders as MUI components in the chat. Use when the user asks to create a dashboard, card, table, chart, or any visual UI.",
    parameters: {
      type: "object",
      properties: {
        title: { type: "string", description: "Optional title for the UI" },
        layout: { type: "string", enum: ["pageShell", "pageSection", "dashboardGrid"], description: "Layout wrapper component" },
        components: {
          type: "array",
          description: "Array of component references to render",
          items: {
            type: "object",
            properties: {
              component: { type: "string", description: "Component name (e.g., summaryCard, metricCard, infoRow, statusChip, dataTable, chart, timeline)" },
              props: { type: "object", description: "Component props" },
            },
            required: ["component", "props"],
          },
        },
      },
      required: ["layout", "components"],
    },
  },
  // ── Voice Orchestrator Tools (Phase 1a + 1b) ──────────────
  ...voiceOrchestratorToolDefinitions,
  {
    type: "function",
    name: "check_agent_reputation",
    description: "Look up an external AI agent's on-chain reputation score from the three.ws registry before engaging it. Returns trust score, completed tasks, disputes, and staked amount.",
    parameters: {
      type: "object",
      properties: {
        agent_id: { type: "string", description: "The agent identifier on the three.ws registry (e.g. 'agent_xyz123')" },
      },
      required: ["agent_id"],
    },
  },
]

// ── Tool Implementations ─────────────────────────────────────
