//! IDs are insertion indices. Depending only on existing nodes keeps additions acyclic.
use super::{invalid, Result};
use athena_runtime::CancellationToken;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskStatus {
    Pending,
    Running,
    Completed,
    Cancelled,
}

#[derive(Debug)]
pub struct TaskNode<T> {
    pub task: T,
    pub dependencies: Vec<usize>,
    pub status: TaskStatus,
    token: CancellationToken,
}

pub struct ResearchDag<T> {
    root: CancellationToken,
    nodes: Vec<TaskNode<T>>,
}

impl<T> ResearchDag<T> {
    pub fn new(parent: &CancellationToken) -> Self {
        Self {
            root: parent.child_token(),
            nodes: Vec::new(),
        }
    }

    pub fn nodes(&self) -> &[TaskNode<T>] {
        &self.nodes
    }

    pub fn add(&mut self, task: T, dependencies: &[usize]) -> Result<usize> {
        let id = self.nodes.len();
        if dependencies.iter().any(|&dep| dep >= id) {
            return Err(invalid("A dependency must already exist in this DAG."));
        }
        self.nodes.push(TaskNode {
            task,
            dependencies: dependencies.to_vec(),
            status: TaskStatus::Pending,
            token: self.root.child_token(),
        });
        self.refresh();
        Ok(id)
    }

    /// Observe external token cancellation and propagate it through fan-in and fan-out.
    pub fn refresh(&mut self) {
        for id in 0..self.nodes.len() {
            let node = &self.nodes[id];
            if matches!(node.status, TaskStatus::Pending | TaskStatus::Running)
                && (node.token.is_cancelled()
                    || node
                        .dependencies
                        .iter()
                        .any(|&dep| self.nodes[dep].status == TaskStatus::Cancelled))
            {
                self.nodes[id].token.cancel();
                self.nodes[id].status = TaskStatus::Cancelled;
            }
        }
    }

    fn is_ready(&self, node: &TaskNode<T>) -> bool {
        node.status == TaskStatus::Pending
            && node
                .dependencies
                .iter()
                .all(|&dep| self.nodes[dep].status == TaskStatus::Completed)
    }

    pub fn ready(&mut self) -> Vec<usize> {
        self.refresh();
        self.nodes
            .iter()
            .enumerate()
            .filter_map(|(id, node)| self.is_ready(node).then_some(id))
            .collect()
    }

    pub fn start(&mut self, id: usize) -> Result<CancellationToken> {
        self.refresh();
        if !self.nodes.get(id).is_some_and(|node| self.is_ready(node)) {
            return Err(invalid("Only a ready task may start."));
        }
        self.nodes[id].status = TaskStatus::Running;
        Ok(self.nodes[id].token.clone())
    }

    pub fn complete(&mut self, id: usize) -> Result<()> {
        self.refresh();
        let node = self
            .nodes
            .get_mut(id)
            .ok_or_else(|| invalid("Unknown task."))?;
        if node.status != TaskStatus::Running {
            return Err(invalid("Only a running task may complete."));
        }
        node.status = TaskStatus::Completed;
        Ok(())
    }

    pub fn cancel(&mut self, id: usize) -> Result<()> {
        let node = self.nodes.get(id).ok_or_else(|| invalid("Unknown task."))?;
        if node.status == TaskStatus::Completed {
            return Err(invalid("Task already completed."));
        }
        node.token.cancel();
        self.refresh();
        Ok(())
    }
}
