impl Statement {
    pub fn is_mutating(&self) -> bool {
        matches!(
            self,
            Self::CreateTable { .. }
                | Self::CreateIndex { .. }
                | Self::DropTable { .. }
                | Self::AlterTableAddColumn { .. }
                | Self::AlterTableDropColumn { .. }
                | Self::AlterTableRenameColumn { .. }
                | Self::Insert { .. }
                | Self::InsertRows { .. }
                | Self::Update { .. }
                | Self::Delete { .. }
                | Self::AdvancedInsert(_)
                | Self::AdvancedUpdate(_)
                | Self::AdvancedDelete(_)
        )
    }

    pub fn parameter_count(&self) -> usize {
        statement_parameter_count(self)
    }

    pub fn bind_params(&self, params: &[Value]) -> Result<Self> {
        let required = self.parameter_count();
        if params.len() != required {
            return Err(DbError::invalid_input(format!(
                "prepared statement expects {required} parameters but received {}",
                params.len()
            )));
        }
        bind_statement(self, params)
    }
}
