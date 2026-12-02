use super::{Lexer, LexerError, Result};
use crate::expressions::token::{TableReference, TableSpecifier, TokenType};

impl Lexer<'_> {
    // Read a bracketed field without running the formula lexer. A column name can
    // contain characters such as commas, numbers, hashes and escaped brackets.
    fn read_table_field(&mut self) -> Result<String> {
        let mut name = String::new();
        while let Some(character) = self.read_next_char() {
            match character {
                ']' => return Ok(name),
                '\'' if self.peek_char().is_some_and(|next| "[]#@'".contains(next)) => {
                    if let Some(escaped) = self.read_next_char() {
                        name.push(escaped);
                    }
                }
                other => name.push(other),
            }
        }
        Err(self.set_error("Unclosed structured reference", self.position))
    }

    fn read_table_column(&mut self) -> Result<String> {
        self.consume_whitespace();
        self.expect_char('[')?;
        self.read_table_field()
    }

    fn read_table_columns(&mut self, first: String) -> Result<TableReference> {
        self.consume_whitespace();
        if self.peek_char() == Some(':') {
            self.position += 1;
            let last = self.read_table_column()?;
            Ok(TableReference::RangeReference((first, last)))
        } else {
            Ok(TableReference::ColumnReference(first))
        }
    }

    fn table_specifier(&self, name: &str) -> Result<TableSpecifier> {
        match name.to_ascii_lowercase().as_str() {
            "#all" => Ok(TableSpecifier::All),
            "#data" => Ok(TableSpecifier::Data),
            "#headers" => Ok(TableSpecifier::Headers),
            "#this row" => Ok(TableSpecifier::ThisRow),
            "#totals" => Ok(TableSpecifier::Totals),
            _ => Err(LexerError {
                position: self.position,
                message: format!("Unknown table specifier {name}"),
            }),
        }
    }

    pub(crate) fn consume_structured_reference(&mut self, table_name: &str) -> Result<TokenType> {
        let start = self.position;
        self.expect_char('[')?;
        let mut specifier = None;
        let table_reference = match self.peek_char() {
            Some(']') => {
                self.position += 1;
                None
            }
            Some('#') => {
                let field = self.read_table_field()?;
                specifier = Some(self.table_specifier(&field)?);
                None
            }
            Some('@') => {
                self.position += 1;
                specifier = Some(TableSpecifier::ThisRow);
                if self.peek_char() == Some('[') {
                    let first = self.read_table_column()?;
                    let columns = self.read_table_columns(first)?;
                    self.consume_whitespace();
                    self.expect_char(']')?;
                    Some(columns)
                } else {
                    let field = self.read_table_field()?;
                    (!field.is_empty()).then_some(TableReference::ColumnReference(field))
                }
            }
            Some('[') => {
                self.position += 1;
                let is_specifier = self.peek_char() == Some('#');
                let first = self.read_table_field()?;
                self.consume_whitespace();
                let columns = if is_specifier {
                    specifier = Some(self.table_specifier(&first)?);
                    if self.peek_char() == Some(',') {
                        self.position += 1;
                        let first = self.read_table_column()?;
                        Some(self.read_table_columns(first)?)
                    } else {
                        None
                    }
                } else {
                    Some(self.read_table_columns(first)?)
                };
                self.consume_whitespace();
                self.expect_char(']')?;
                columns
            }
            _ => Some(TableReference::ColumnReference(self.read_table_field()?)),
        };
        let suffix: String = self.chars[start..self.position].iter().collect();
        Ok(TokenType::StructuredReference {
            text: format!("{table_name}{suffix}"),
            table_name: table_name.to_string(),
            specifier,
            table_reference,
        })
    }
}
