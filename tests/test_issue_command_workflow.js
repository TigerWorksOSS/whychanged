const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');

const root = path.resolve(__dirname, '..');
const workflow = fs.readFileSync(path.join(root, '.github/workflows/claim.yml'), 'utf8');
const marker = '          script: |\n';
const script = workflow.split(marker, 2)[1]
  .split('\n')
  .map((line) => line.startsWith('            ') ? line.slice(12) : line)
  .join('\n');

function issue(overrides = {}) {
  return {
    number: 17,
    state: 'open',
    labels: [{ name: 'approved' }],
    assignees: [],
    status: null,
    ...overrides,
  };
}

async function runWorkflow({
  eventName = 'issue_comment',
  initialIssue,
  body = '/claim',
  login = 'demo',
  approver = 'maintainer',
  pages = [],
  closedEventSnapshots = [[], []],
  issueSnapshots,
  updateError,
  updateResponseStatus,
} = {}) {
  const state = structuredClone(initialIssue ?? pages[0]?.[0]);
  const calls = { updates: [], comments: [], deletedComments: 0, warnings: [], released: [], order: [] };
  let issueRead = 0;
  let timelineRead = 0;
  const github = {
    rest: {
      issues: {
        get: async () => {
          calls.order.push('get');
          const response = issueSnapshots?.[issueRead] ?? state;
          issueRead += 1;
          return { data: structuredClone(response) };
        },
        update: async (input) => {
          calls.order.push('update');
          calls.updates.push(input);
          if (updateError) throw updateError;
          state.status = updateResponseStatus ?? {
            id: `status-${input.status.toLowerCase().replaceAll(' ', '-')}`,
            name: input.status,
            category: input.status === 'In progress' ? 'started' : 'planned',
          };
          state.state = 'open';
          return { data: structuredClone(state) };
        },
        removeAssignees: async ({ assignees }) => {
          calls.released.push(...assignees);
          state.assignees = state.assignees.filter((user) => !assignees.includes(user.login));
          return { data: structuredClone(state) };
        },
        addAssignees: async ({ assignees }) => {
          state.assignees.push(...assignees.map((assignee) => ({ login: assignee })));
          return { data: structuredClone(state) };
        },
        addLabels: async ({ labels }) => {
          state.labels.push(...labels.map((name) => ({ name })));
          return { data: structuredClone(state.labels) };
        },
        getLabel: async () => ({ data: { name: 'approved' } }),
        createLabel: async () => ({ data: { name: 'approved' } }),
        createComment: async ({ body: commentBody }) => {
          calls.comments.push(commentBody);
          return { data: { id: calls.comments.length } };
        },
        deleteComment: async () => {
          calls.deletedComments += 1;
          return { data: {} };
        },
      },
      listForRepo: async () => ({ data: [] }),
    },
    graphql: async (query) => {
      if (query.includes('CLOSED_EVENT')) {
        calls.order.push('closed-events');
        const snapshot = closedEventSnapshots[Math.min(timelineRead, closedEventSnapshots.length - 1)] ?? [];
        timelineRead += 1;
        return { repository: { issue: { timelineItems: { nodes: snapshot.map((id) => ({ id })) } } } };
      }
      if (query.includes('ASSIGNED_EVENT')) {
        return {
          repository: {
            issue: {
              state: 'OPEN',
              closedByPullRequestsReferences: { totalCount: 0 },
              timelineItems: {
                nodes: [{
                  createdAt: new Date(Date.now() - 6 * 24 * 60 * 60 * 1000).toISOString(),
                  actor: { login: 'github-actions[bot]' },
                  assignee: { login: 'demo' },
                }],
              },
            },
          },
        };
      }
      return {
        repository: {
          issue: { closedByPullRequestsReferences: { totalCount: 0 } },
          issues: { nodes: [], pageInfo: { hasNextPage: false, endCursor: null } },
        },
      };
    },
    paginate: {
      iterator: async function* () {
        for (const page of pages) yield { data: page };
      },
    },
  };
  const context = {
    eventName,
    repo: { owner: 'TigerWorksOSS', repo: 'whychanged' },
    payload: {
      issue: state ? { number: state.number } : undefined,
      comment: { body, id: 99, user: { login } },
    },
  };
  const core = { warning: (message) => calls.warnings.push(message) };
  const action = new Function(
    'github', 'context', 'process', 'core',
    `return (async () => {\n${script}\n})();`,
  );
  let error;
  try {
    await action(github, context, { env: { ISSUE_APPROVER: approver } }, core);
  } catch (caught) {
    error = caught;
  }
  return { calls, state, error };
}

async function main() {
  const claimed = await runWorkflow({
    initialIssue: issue({ assignees: [{ login: 'demo' }], status: { id: 'todo', name: 'Todo' } }),
  });
  assert.equal(claimed.error, undefined);
  assert.deepEqual(claimed.calls.updates.map((call) => call.status), ['In progress']);
  assert.equal(claimed.state.status.name, 'In progress');
  assert.deepEqual(claimed.calls.order, [
    'get', 'get', 'closed-events', 'get', 'update', 'get', 'closed-events',
  ]);

  const newlyClaimed = await runWorkflow({
    initialIssue: issue({ status: null }),
    body: '/claim',
  });
  assert.equal(newlyClaimed.error, undefined);
  assert.deepEqual(newlyClaimed.calls.updates.map((call) => call.status), ['In progress']);
  assert.equal(newlyClaimed.state.assignees[0].login, 'demo');
  assert.match(newlyClaimed.calls.comments[0], /You are now assigned to this issue/);

  const repeatedClaim = await runWorkflow({
    initialIssue: issue({ assignees: [{ login: 'demo' }], status: { id: 'started', name: 'In progress' } }),
  });
  assert.equal(repeatedClaim.error, undefined);
  assert.equal(repeatedClaim.calls.updates.length, 0);

  const inReview = await runWorkflow({
    initialIssue: issue({ assignees: [{ login: 'demo' }], status: { id: 'review', name: 'In review' } }),
  });
  assert.equal(inReview.error, undefined);
  assert.equal(inReview.calls.updates.length, 0);
  assert.equal(inReview.state.status.name, 'In review');

  const approved = await runWorkflow({
    initialIssue: issue({ status: null }),
    body: '/approve',
    login: 'maintainer',
  });
  assert.equal(approved.error, undefined);
  assert.deepEqual(approved.calls.updates.map((call) => call.status), ['Todo']);
  assert.equal(approved.state.status.name, 'Todo');
  assert.equal(approved.calls.deletedComments, 1);
  assert.match(approved.calls.comments[0], /This issue is approved/);

  const unclaimed = await runWorkflow({
    initialIssue: issue({ assignees: [{ login: 'demo' }], status: { name: 'In progress' } }),
    body: '/unclaim',
  });
  assert.equal(unclaimed.error, undefined);
  assert.deepEqual(unclaimed.calls.updates.map((call) => call.status), ['Todo']);
  assert.equal(unclaimed.state.assignees.length, 0);
  assert.match(unclaimed.calls.comments[0], /You have been unassigned from this issue/);

  const ignoredStatus = await runWorkflow({
    initialIssue: issue({ status: null }),
    body: '/approve',
    login: 'maintainer',
    updateResponseStatus: { id: 'backlog', name: 'Backlog', category: 'backlog' },
  });
  assert.match(ignoredStatus.error?.message ?? '', /did not set issue #17 status to "Todo"/);
  assert.equal(ignoredStatus.calls.deletedComments, 0);
  assert.equal(ignoredStatus.calls.comments.length, 0);

  const unclaimFailure = await runWorkflow({
    initialIssue: issue({ assignees: [{ login: 'demo' }], status: { name: 'In progress' } }),
    body: '/unclaim',
    updateError: new Error('simulated status API failure'),
  });
  assert.match(unclaimFailure.error?.message ?? '', /simulated status API failure/);
  assert.match(unclaimFailure.calls.comments[0], /unassigned, but the issue status could not be set to `Todo`/);
  assert.deepEqual(unclaimFailure.calls.released, ['demo']);

  const expired = await runWorkflow({
    eventName: 'schedule',
    pages: [[issue({ assignees: [{ login: 'demo' }], status: { name: 'In progress' } })]],
  });
  assert.equal(expired.error, undefined);
  assert.deepEqual(expired.calls.released, ['demo']);
  assert.deepEqual(expired.calls.updates.map((call) => call.status), ['Todo']);
  assert.match(expired.calls.comments[0], /claim expired/);

  const closedRace = await runWorkflow({
    initialIssue: issue({ assignees: [{ login: 'demo' }], status: { name: 'Todo' } }),
    closedEventSnapshots: [[], ['close-during-status-write']],
  });
  assert.match(closedRace.error?.message ?? '', /closed while its status was being updated/);
  assert.equal(closedRace.calls.updates.length, 1);
  assert.equal(closedRace.calls.comments.length, 0);

  const closedBeforeWrite = await runWorkflow({
    initialIssue: issue({ assignees: [{ login: 'demo' }], status: { name: 'Todo' } }),
    issueSnapshots: [
      issue({ assignees: [{ login: 'demo' }], status: { name: 'Todo' } }),
      issue({ assignees: [{ login: 'demo' }], status: { name: 'Todo' } }),
      issue({ state: 'closed', assignees: [{ login: 'demo' }], status: { name: 'Done' } }),
    ],
  });
  assert.equal(closedBeforeWrite.error, undefined);
  assert.equal(closedBeforeWrite.calls.updates.length, 0);

  console.log('issue command behavior checks passed');
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
