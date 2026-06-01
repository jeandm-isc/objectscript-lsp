#[cfg(test)]
mod tests {
    use crate::backend_testing::BackendTester;
    use objectscript_core::common::{
        collect_error_nodes, get_keyword_and_value, get_node_children, method_keywords,
        pretty_print_tree,
    };
    use objectscript_core::parse_structures::{FileType, Language, RefactorLevel};
    use objectscript_core::refactor::{refactor_legacy_do_statements, refactor_conditionals};
    use objectscript_core::workspace::ProjectState;
    use std::collections::HashSet;
    use std::env;
    use std::path::PathBuf;
    use tower_lsp::lsp_types::Url;
    use tree_sitter::{Parser, Point, Query, QueryCursor, StreamingIterator};
    use tree_sitter_objectscript::LANGUAGE_OBJECTSCRIPT_UDL;
    use tree_sitter_objectscript_routine::LANGUAGE_OBJECTSCRIPT_ROUTINE;

    fn parse_cls(code: &str) -> tree_sitter::Tree {
        let mut parser = Parser::new();
        parser
            .set_language(&LANGUAGE_OBJECTSCRIPT_UDL.into())
            .expect("failed to load objectscript grammar");
        parser.parse(code, None).expect("parse returned None")
    }

    fn parse_routine(code: &str) -> tree_sitter::Tree {
        let mut parser = Parser::new();
        parser
            .set_language(&LANGUAGE_OBJECTSCRIPT_ROUTINE.into())
            .expect("failed to load objectscript grammar");
        parser.parse(code, None).expect("parse returned None")
    }

    async fn setup_backend_and_workspace(project_root: PathBuf) -> (BackendTester, Url) {
        // create projectState and set the projectRoot
        let state = ProjectState::new();
        if state
            .project_root_path
            .set(Some(project_root.clone()))
            .is_err()
        {
            eprintln!("failed to set the root path");
        }
        let backend = BackendTester::new();
        let uri = Url::from_file_path(project_root).unwrap();
        backend.add_project(uri.clone(), state);

        let _ = backend.index_workspace(&uri).await;
        (backend, uri)
    }

    fn pretty_print_workspace(project_data: &objectscript_core::workspace::ProjectData) {
        println!("================ Workspace ================");
        println!("documents:");
        for (url, document) in &project_data.documents {
            println!("  {}", url.path());
            println!("    content: {}", document.content);
            println!("    file_type: {:?}", document.file_type);
            println!("    class_name: {:?}", document.class_name);
            println!("    routine_name: {:?}", document.routine_name);
            println!("    class_id: {:?}", document.class_id);
            println!("    routine_id: {:?}", document.routine_id);
            println!(
                "    local_semantic_model_id: {:?}",
                document.local_semantic_model_id
            );
            println!("    scope_tree: {:#?}", document.scope_tree);
        }
        println!("classes: {:#?}", project_data.classes);
        println!("routines: {:#?}", project_data.routines);
        println!("class_defs: {:#?}", project_data.class_defs);
        println!("routine_defs: {:#?}", project_data.routine_defs);
        println!("pub_method_defs: {:#?}", project_data.pub_method_defs);
        println!("pub_procedure_defs: {:#?}", project_data.pub_procedure_defs);
        println!(
            "pub_subroutine_defs: {:#?}",
            project_data.pub_subroutine_defs
        );
        println!("pub_var_defs: {:#?}", project_data.pub_var_defs);
        println!(
            "routine_pub_var_defs: {:#?}",
            project_data.routine_pub_var_defs
        );
        println!("pub_oref_defs: {:#?}", project_data.pub_oref_defs);
        println!(
            "routine_pub_oref_defs: {:#?}",
            project_data.routine_pub_oref_defs
        );
        println!("override_index: {:#?}", project_data.override_index);
        println!(
            "global_semantic_model: {:#?}",
            project_data.global_semantic_model
        );
    }

    fn point_for_substring_n(content: &str, needle: &str, occurrence: usize) -> Point {
        assert!(occurrence > 0, "occurrence must be >= 1");
        let mut start = 0usize;
        let mut found_at = None;
        for _ in 0..occurrence {
            let Some(idx) = content[start..].find(needle) else {
                panic!(
                    "failed to find occurrence {} of substring {:?}",
                    occurrence, needle
                );
            };
            found_at = Some(start + idx);
            start = start + idx + needle.len();
        }
        let byte_index = found_at.expect("occurrence lookup should set found_at");
        point_from_byte_index(content, byte_index)
    }

    fn point_for_substring(content: &str, needle: &str) -> Point {
        point_for_substring_n(content, needle, 1)
    }

    fn point_from_byte_index(content: &str, byte_index: usize) -> Point {
        assert!(
            byte_index <= content.len(),
            "byte index out of bounds for content"
        );
        let mut row = 0usize;
        let mut column = 0usize;
        for b in content.as_bytes().iter().take(byte_index) {
            if *b == b'\n' {
                row += 1;
                column = 0;
            } else {
                column += 1;
            }
        }
        Point { row, column }
    }

    #[test]
    fn test_get_keyword_and_value() {
        let (not, keyword, values) = get_keyword_and_value("ClientDataType = longvarchar");
        let value = values.get(0).copied();
        assert!(!not);
        assert_eq!(keyword, "clientdatatype");
        assert_eq!(value, Some("longvarchar"));
        let (not, keyword, values) = get_keyword_and_value("ClientDataType=longvarchar");
        let value = values.get(0).copied();
        assert!(!not);
        assert_eq!(keyword, "clientdatatype");
        assert_eq!(value, Some("longvarchar"));
        let (not, keyword, values) = get_keyword_and_value("ProcedureBlock = 1");
        let value = values.get(0).copied();
        assert!(!not);
        assert_eq!(keyword, "procedureblock");
        assert_eq!(value, Some("1"));
        let (not, keyword, _) = get_keyword_and_value("Not ProcedureBlock");
        assert!(not);
        assert_eq!(keyword, "procedureblock");
    }

    #[test]
    fn test_keywords() {
        let code = r#"
        Class Demo.Test
        {
          Method newVarChange() [ProcedureBlock=1] {
            set x = 2
            w x
          }
        }
        "#;
        let tree = parse_cls(code);
        let query_str = "(method_keywords) @method_keyword";
        let language = LANGUAGE_OBJECTSCRIPT_UDL.into();
        let query = Query::new(&language, query_str).unwrap();
        let mut cursor = QueryCursor::new();
        let mut iter: tree_sitter::QueryMatches<'_, '_, &[u8], &[u8]> = cursor.matches(&query, tree.root_node(), code.as_bytes());
        if let Some(m) = iter.next() {
            let method_keywords_node = m.captures[0].node;
            let result = method_keywords(method_keywords_node, code);
        assert_eq!(
            result,
            (Some(true), None, None, true, Vec::new()));
        }
    }

    #[tokio::test]
    async fn test_variables() {
        let project_root = env::current_dir()
            .unwrap()
            .join("objectscript-tests")
            .join("variables");
        let document_url = Url::from_file_path(
            env::current_dir()
                .unwrap()
                .join("objectscript-tests")
                .join("variables")
                .join("testing-variable-building.cls"),
        )
        .unwrap();
        let (backend, uri) = setup_backend_and_workspace(project_root).await;
        let project_state = backend.get_project(&uri).unwrap();

        let (tree, content, before_public_variables, before_classes) = {
            let project_data = project_state.data.read();
            let (_file_type, content, _version, tree) =
                project_data.get_document_info(&document_url).unwrap();
            (
                tree,
                content,
                project_data.pub_var_defs.clone(),
                project_data.classes.clone(),
            )
        };

        assert_eq!(before_classes.len(), 3);
        assert!(before_classes.contains_key("SuperClass"));
        assert!(before_classes.contains_key("SubClassOne"));
        assert!(before_classes.contains_key("SubClassTwo"));

        let before_x = before_public_variables
            .get("x")
            .expect("missing public variable x");
        assert_eq!(
            before_x
                .get("SuperClass")
                .expect("missing x defs for SuperClass")
                .len(),
            2
        );
        assert_eq!(
            before_x
                .get("SubClassOne")
                .expect("missing x defs for SubClassOne")
                .len(),
            1
        );
        assert_eq!(
            before_x
                .get("SubClassTwo")
                .expect("missing x defs for SubClassTwo")
                .len(),
            1
        );
        let before_y = before_public_variables
            .get("y")
            .expect("missing public variable y");
        assert_eq!(before_y.len(), 1);
        assert_eq!(
            before_y
                .get("SuperClass")
                .expect("missing y defs for SuperClass")
                .len(),
            2
        );

        project_state.update_document(document_url, tree, FileType::Cls, 1, content.as_str());

        let (
            after_public_variables,
            after_classes,
            super_class_id,
            sub_one_class_id,
            sub_two_class_id,
            gsm_classes,
        ) = {
            let project_data = project_state.data.read();
            let super_class_id = *project_data
                .classes
                .get("SuperClass")
                .expect("missing SuperClass id");
            let sub_one_class_id = *project_data
                .classes
                .get("SubClassOne")
                .expect("missing SubClassOne id");
            let sub_two_class_id = *project_data
                .classes
                .get("SubClassTwo")
                .expect("missing SubClassTwo id");
            (
                project_data.pub_var_defs.clone(),
                project_data.classes.clone(),
                super_class_id,
                sub_one_class_id,
                sub_two_class_id,
                project_data.global_semantic_model.classes.clone(),
            )
        };

        assert_eq!(after_classes.len(), 3);
        assert!(after_classes.contains_key("SuperClass"));
        assert!(after_classes.contains_key("SubClassOne"));
        assert!(after_classes.contains_key("SubClassTwo"));

        let after_x = after_public_variables
            .get("x")
            .expect("missing public variable x after update");
        assert_eq!(
            after_x
                .get("SuperClass")
                .expect("missing x defs for SuperClass after update")
                .len(),
            2
        );
        assert_eq!(
            after_x
                .get("SubClassOne")
                .expect("missing x defs for SubClassOne after update")
                .len(),
            1
        );
        assert_eq!(
            after_x
                .get("SubClassTwo")
                .expect("missing x defs for SubClassTwo after update")
                .len(),
            1
        );
        let after_y = after_public_variables
            .get("y")
            .expect("missing public variable y after update");
        assert_eq!(after_y.len(), 1);
        assert_eq!(
            after_y
                .get("SuperClass")
                .expect("missing y defs for SuperClass after update")
                .len(),
            2
        );

        assert_eq!(
            gsm_classes[sub_one_class_id.0].inherited_classes,
            vec![super_class_id]
        );
        assert_eq!(
            gsm_classes[sub_two_class_id.0].inherited_classes,
            vec![super_class_id]
        );
    }

    #[tokio::test]
    async fn test_class_keyword_inheritance() {
        // KEYWORDS: language = objectscript, inheritance = right, Not ProcedureBlock
        let project_root = env::current_dir()
            .unwrap()
            .join("objectscript-tests")
            .join("inheritance")
            .join("class-keyword-inheritance.cls");
        let (backend, uri) = setup_backend_and_workspace(project_root).await;
        let project_state = backend.get_project(&uri).unwrap();
        let project_data = project_state.data.read();
        let classes = project_data.classes.clone();
        let gsm = project_data.global_semantic_model.clone();
        for (_class_name, class_id) in classes {
            let class = &gsm.classes[class_id.0];
            assert_eq!(class.is_procedure_block, Some(false));
            assert_eq!(class.default_language, Some(Language::Objectscript));
            assert_eq!(class.inheritance_direction, "right");
            let methods_in_class = gsm.methods.get(&class_id).unwrap();
            // get methods
            for (_method_name, pub_method_id) in class.public_methods.clone() {
                let method = methods_in_class[pub_method_id.0].clone();
                if method.name == "newVarChange" {
                    assert_eq!(method.private_variables.len(), 1);
                    assert_eq!(method.public_variables.len(), 0);
                    assert_eq!(method.is_procedure_block, Some(true));
                    assert_eq!(method.language, Some(Language::Objectscript));
                } else {
                    assert_eq!(method.private_variables.len(), 0);
                    assert_eq!(method.is_procedure_block, Some(false));
                    assert_eq!(method.language, Some(Language::Objectscript));
                }
            }
        }
    }

    #[tokio::test]
    async fn test_sql_gateway_dependencies() {
        let project_root = env::current_dir()
            .unwrap()
            .join("objectscript-tests")
            .join("dependencies")
            .join("queries.cls");
        let (backend, uri) = setup_backend_and_workspace(project_root).await;
        let project_state = backend.get_project(&uri).unwrap();
        let project_data = project_state.data.read();

        let class_id = *project_data
            .classes
            .get("Demo.QueryExamples")
            .expect("missing class Demo.QueryExamples");
        let tracker = project_data
            .dependency_trackers
            .get(&class_id)
            .expect("missing dependency tracker for Demo.QueryExamples");

        assert!(tracker
            .sql_dependencies
            .iter()
            .any(|dep| dep == "sql_gateway_server:Demo.ExtDB"));
        assert!(tracker
            .sql_dependencies
            .iter()
            .any(|dep| dep == "sql_gateway_foreign_table:Demo.ExtPatients"));
        assert!(tracker
            .sql_dependencies
            .iter()
            .any(|dep| dep == "sql_gateway_table_ref:Demo.ExtPatients"));
    }

    #[tokio::test]
    async fn test_method_call_dependency_coverage() {
        let project_root = env::current_dir()
            .unwrap()
            .join("objectscript-tests")
            .join("dependencies")
            .join("method-call-deps.cls");
        let (backend, uri) = setup_backend_and_workspace(project_root).await;
        let project_state = backend.get_project(&uri).unwrap();
        let project_data = project_state.data.read();

        let class_id = *project_data
            .classes
            .get("Demo.MethodCallDependencies")
            .expect("missing class Demo.MethodCallDependencies");
        let class = project_data
            .global_semantic_model
            .classes
            .get(class_id.0)
            .expect("missing class in GSM");

        assert!(class
            .method_calls
            .iter()
            .any(|site| site.callee_class == "External.ClassOne" && site.callee_method == "Run"));
        assert!(class
            .method_calls
            .iter()
            .any(|site| site.callee_class == "External.ClassTwo" && site.callee_method == "Ping"));
        assert!(
            class
                .method_calls
                .iter()
                .any(|site| site.callee_class == "External.ClassThree"
                    && site.callee_method == "Pong")
        );
        assert!(class.method_calls.iter().any(|site| {
            site.callee_class == "Demo.MethodCallDependencies" && site.callee_method == "LocalSelf"
        }));
        // EC-DEP-006: unresolved external symbols are preserved as dependencies with no symbol resolution.
        assert!(class
            .method_calls
            .iter()
            .filter(|site| site.callee_class.starts_with("External."))
            .all(|site| site.callee_symbol.is_none()));

        let tracker = project_data
            .dependency_trackers
            .get(&class_id)
            .expect("missing dependency tracker for Demo.MethodCallDependencies");

        assert!(tracker.method_dependencies.iter().any(|site| {
            site.callee_class == "External.ClassOne" && site.callee_method == "Run"
        }));
        assert!(tracker.method_dependencies.iter().any(|site| {
            site.callee_class == "External.ClassTwo" && site.callee_method == "Ping"
        }));
        assert!(tracker.method_dependencies.iter().any(|site| {
            site.callee_class == "External.ClassThree" && site.callee_method == "Pong"
        }));
        assert!(!tracker.method_dependencies.iter().any(|site| {
            site.callee_class == "Demo.MethodCallDependencies" && site.callee_method == "LocalSelf"
        }));
    }

    #[tokio::test]
    async fn test_oref_dependencies_track_oref_method_usage() {
        let project_root = env::current_dir()
            .unwrap()
            .join("objectscript-tests")
            .join("dependencies")
            .join("oref-usage-deps.cls");
        let (backend, uri) = setup_backend_and_workspace(project_root).await;
        let project_state = backend.get_project(&uri).unwrap();
        let project_data = project_state.data.read();

        let class_id = *project_data
            .classes
            .get("Demo.OrefUsageDependencies")
            .expect("missing class Demo.OrefUsageDependencies");
        let tracker = project_data
            .dependency_trackers
            .get(&class_id)
            .expect("missing dependency tracker for Demo.OrefUsageDependencies");

        assert!(tracker
            .oref_dependencies
            .iter()
            .any(|dep| dep.class_name == "External.PublicOrefClass"));
        assert!(tracker
            .oref_dependencies
            .iter()
            .any(|dep| dep.class_name == "External.PrivateOrefClass"));
        assert!(!tracker
            .oref_dependencies
            .iter()
            .any(|dep| dep.class_name == "External.UnusedOrefClass"));
    }

    #[tokio::test]
    // EC-GDEF-001
    async fn test_goto_definition_private_variable_procedure_block() {
        let file_path = env::current_dir()
            .unwrap()
            .join("objectscript-tests")
            .join("inheritance")
            .join("class-keyword-inheritance.cls");
        let (backend, uri) = setup_backend_and_workspace(file_path.clone()).await;
        let project_state = backend.get_project(&uri).expect("missing project state");
        let document_url = Url::from_file_path(file_path).expect("failed to create file url");
        let project_data = project_state.data.read();

        let document = project_data
            .documents
            .get(&document_url)
            .expect("missing class-keyword-inheritance document");
        let content = document.content.as_str();
        let use_point = point_for_substring(content, "w x");
        let set_point = point_for_substring(content, "set x = 2");

        let locations = project_data.get_variable_symbol_location(
            document_url.clone(),
            use_point,
            "x".to_string(),
            "newVarChange".to_string(),
        );

        assert_eq!(locations.len(), 1);
        assert_eq!(locations[0].0, document_url);
        assert_eq!(locations[0].1.start_point.row, set_point.row);
    }

    #[tokio::test]
    // EC-GDEF-002, EC-GDEF-005
    async fn test_goto_definition_public_variable_scope_and_workspace_resolution() {
        let project_root = env::current_dir()
            .unwrap()
            .join("objectscript-tests")
            .join("variables");
        let document_url = Url::from_file_path(
            env::current_dir()
                .unwrap()
                .join("objectscript-tests")
                .join("variables")
                .join("testing-variable-building.cls"),
        )
        .expect("failed to build document url");
        let (backend, uri) = setup_backend_and_workspace(project_root).await;
        let project_state = backend.get_project(&uri).expect("missing project state");
        let project_data = project_state.data.read();

        let document = project_data
            .documents
            .get(&document_url)
            .expect("missing testing-variable-building document");
        let content = document.content.as_str();

        // In multiplePubVarDefs, y is defined in the same method scope and should resolve to one symbol.
        let y_use_point = point_for_substring_n(content, "w y", 2);
        let y_def_point = point_for_substring(content, "set y = 24");
        let y_locations = project_data.get_variable_symbol_location(
            document_url.clone(),
            y_use_point,
            "y".to_string(),
            "multiplePubVarDefs".to_string(),
        );
        assert_eq!(y_locations.len(), 1);
        assert_eq!(y_locations[0].0, document_url);
        assert_eq!(y_locations[0].1.start_point.row, y_def_point.row);

        // In multiplePubVarDefs, x is not in current scope, so workspace-wide public definitions are returned.
        let x_use_point = point_for_substring_n(content, "w x", 2);
        let x_locations = project_data.get_variable_symbol_location(
            document_url,
            x_use_point,
            "x".to_string(),
            "multiplePubVarDefs".to_string(),
        );
        assert_eq!(x_locations.len(), 4);
        let paths: HashSet<String> = x_locations
            .into_iter()
            .map(|(url, _)| url.path().to_string())
            .collect();
        assert!(paths
            .iter()
            .any(|p| p.ends_with("testing-variable-building.cls")));
        assert!(paths.iter().any(|p| p.ends_with("subclass.cls")));
        assert!(paths.iter().any(|p| p.ends_with("subclass_two.cls")));
    }

    #[tokio::test]
    async fn test_routines() {
        let project_root = env::current_dir()
            .unwrap()
            .join("objectscript-tests")
            .join("routines");
        let (backend, uri) = setup_backend_and_workspace(project_root).await;
        let project_state = backend.get_project(&uri).expect("missing project state");
        let project_data = project_state.data.read();
        pretty_print_workspace(&project_data);
    }

    #[tokio::test]
    async fn test_nested_refactor() {
        let test_route = env::current_dir()
            .unwrap()
            .join("objectscript-tests")
            .join("nested_dots");
        let actual_result_path = test_route.join("test-nested-refactor-actual.mac");
        let expected_result_path = test_route.join("test-nested-refactor-expected.mac");
        let test_mac_path = test_route.join("test-nested-refactor.mac");
        let test_mac_url = Url::from_file_path(&test_mac_path).unwrap();
        let (backend, uri) = setup_backend_and_workspace(test_route).await;
        let project_state = backend.get_project(&uri).expect("missing project state");
        let project_data = project_state.data.read();
        let refactored = project_data
            .refactor(RefactorLevel::DoCommands)
            .into_iter()
            .find_map(|(content, url)| (url == test_mac_url).then_some(content))
            .expect("missing planned refactor for test_nested_refactor.mac");
        std::fs::write(&actual_result_path, &refactored).unwrap();
        let actual_contents =
            std::fs::read_to_string(&actual_result_path).unwrap();
        let expected_contents =
            std::fs::read_to_string(expected_result_path).unwrap();
        assert_eq!(actual_contents, expected_contents)

    }

    #[tokio::test]
    async fn test_dotted_block() {
        let test_route = env::current_dir()
            .unwrap()
            .join("objectscript-tests")
            .join("dotted-block");
        let actual_result_path = test_route.join("test-dotted-block-actual.mac");
        let expected_result_path = test_route.join("test-dotted-block-expected.mac");
        let _ = std::fs::remove_file(&actual_result_path);
        let test_mac_path = test_route.join("test-dotted-block.mac");
        let test_mac_url = Url::from_file_path(&test_mac_path).unwrap();
        let (backend, uri) = setup_backend_and_workspace(test_route).await;
        let project_state = backend.get_project(&uri).expect("missing project state");
        let project_data = project_state.data.read();
        let refactored = project_data
            .refactor(RefactorLevel::DoCommands)
            .into_iter()
            .find_map(|(content, url)| (url == test_mac_url).then_some(content))
            .expect("missing planned refactor for test_dotted_block.mac");
        std::fs::write(&actual_result_path, &refactored).unwrap();
        let actual_contents =
            std::fs::read_to_string(&actual_result_path).unwrap();
        let expected_contents =
            std::fs::read_to_string(expected_result_path).unwrap();
        assert_eq!(expected_contents, actual_contents);
    }

    #[tokio::test]
    async fn test_large_dotted_statements() {
        let routines_root = env::current_dir()
            .unwrap()
            .join("objectscript-tests")
            .join("local");
        let actual_result_path = routines_root.join("test-large-dotted-statements-actual.mac");
        let expected_result_path = routines_root.join("test-large-dotted-statements-expected.mac");
        let _ = std::fs::remove_file(&actual_result_path);
        let test_mac_path = routines_root.join("test-large-dotted-statements.mac");
        let test_mac_url = Url::from_file_path(&test_mac_path).unwrap();
        let (backend, uri) = setup_backend_and_workspace(routines_root).await;
        let project_state = backend.get_project(&uri).expect("missing project state");
        let project_data = project_state.data.read();
        let refactored = project_data
            .refactor(RefactorLevel::DoCommands)
            .into_iter()
            .find_map(|(content, url)| (url == test_mac_url).then_some(content))
            .expect("missing planned refactor for test-refactor-do.mac");
        std::fs::write(&actual_result_path, &refactored).unwrap();
        let actual_content =
            std::fs::read_to_string(&actual_result_path).unwrap();
        let expected_content =
            std::fs::read_to_string(&expected_result_path).unwrap();
        assert_eq!(
            actual_content,
            expected_content,
        );

    }

    #[tokio::test]
    async fn test_refactor_do() {
        let routines_root = env::current_dir()
            .unwrap()
            .join("objectscript-tests")
            .join("routines");
        let actual_result_path = routines_root.join("test-refactor-do-actual.mac");
        let _ = std::fs::remove_file(&actual_result_path);

        let test_mac_path = routines_root.join("test-refactor-do.mac");
        let test_mac_url = Url::from_file_path(&test_mac_path).unwrap();

        let (backend, uri) = setup_backend_and_workspace(routines_root).await;
        let project_state = backend.get_project(&uri).expect("missing project state");
        let project_data = project_state.data.read();
        let refactored = project_data
            .refactor(RefactorLevel::DoCommands)
            .into_iter()
            .find_map(|(content, url)| (url == test_mac_url).then_some(content))
            .expect("missing planned refactor for test-refactor-do.mac");
        let tree = parse_routine(refactored.as_str());
        std::fs::write(&actual_result_path, &refactored).unwrap();
        let contents =
            std::fs::read_to_string("objectscript-tests/routines/test-refactor-do-expected.mac").unwrap();
        let expected_tree = parse_routine(contents.as_str());
        assert_eq!(
            tree.root_node().to_sexp(),
            expected_tree.root_node().to_sexp(),
        );
    }

    #[test]
    fn refactors_old_dotted_do_into_generated_subroutines() {
        let input = r#"ROUTINE test

check() private
 set x = 2
 set y = 5
 i x = 2 d  d okay
 . set x = 1.2
 . set y = 1.2
 . w !,"goodbye" d
 . . new x
 . . set x = 250
 . quit
  w !,"again x=",x
  w !,"y=",y
  w !,"leaving"
  quit

after
 quit
"#;
        let expected = r#"ROUTINE test

check() private
    set x = 2
    set y = 5
    i x = 2 do checkSubroutine1 d okay
    w !,"again x=",x
    w !,"y=",y
    w !,"leaving"
    quit

checkSubroutine1
    set x = 1.2
    set y = 1.2
    w !,"goodbye"
    do checkSubroutine2
    quit

checkSubroutine2
    new x
    set x = 250
    quit

after
    quit
"#;

        let actual = refactor_legacy_do_statements(input);
        assert_eq!(actual, expected);
    }

    #[test]
    fn refactors_old_if_into_braced_block() {
        let input = r#"ROUTINE test

check()
 i x = 2 set y = 5 set z = 6
 quit
"#;
        let expected = r#"ROUTINE test

check()
 i x = 2 {
    set y = 5
    set z = 6
 }
 quit
"#;

        let actual = refactor_conditionals(input, FileType::Routine);
        assert_eq!(actual, expected);
    }

    #[test]
    fn refactors_nested_old_if_into_consistently_indented_blocks() {
        let input = r#"ROUTINE test

check()
 i x = 2 w hi i y = 5 w goodbye
 quit
"#;
        let expected = r#"ROUTINE test

check()
 i x = 2 {
    w hi
    i y = 5 {
       w goodbye
    }
 }
 quit
"#;

        let actual = refactor_conditionals(input, FileType::Routine);
        assert_eq!(actual, expected);
    }

    #[tokio::test]
    // EC-GIMP-002
    async fn test_goto_implementation_returns_all_subclass_overrides() {
        let project_root = env::current_dir()
            .unwrap()
            .join("objectscript-tests")
            .join("variables");
        let super_url = Url::from_file_path(
            env::current_dir()
                .unwrap()
                .join("objectscript-tests")
                .join("variables")
                .join("testing-variable-building.cls"),
        )
        .expect("failed to build super class url");

        let (backend, uri) = setup_backend_and_workspace(project_root).await;
        let project_state = backend.get_project(&uri).expect("missing project state");
        let project_data = project_state.data.read();

        let locations = project_data.get_method_overrides(super_url, "newVarChange".to_string());
        assert_eq!(locations.len(), 2);
        let paths: HashSet<String> = locations
            .into_iter()
            .map(|(url, _)| url.path().to_string())
            .collect();
        assert!(paths.iter().any(|p| p.ends_with("subclass.cls")));
        assert!(paths.iter().any(|p| p.ends_with("subclass_two.cls")));
    }

    #[tokio::test]
    // EC-GIMP-003
    async fn test_goto_implementation_includes_private_override() {
        let project_root = env::current_dir()
            .unwrap()
            .join("objectscript-tests")
            .join("navigation")
            .join("implementation");
        let super_url =
            Url::from_file_path(project_root.join("super.cls")).expect("failed to build super url");
        let (backend, uri) = setup_backend_and_workspace(project_root).await;
        let project_state = backend.get_project(&uri).expect("missing project state");
        let project_data = project_state.data.read();

        let locations = project_data.get_method_overrides(super_url, "Overridden".to_string());
        assert_eq!(locations.len(), 2);
        let paths: HashSet<String> = locations
            .into_iter()
            .map(|(url, _)| url.path().to_string())
            .collect();
        assert!(paths.iter().any(|p| p.ends_with("sub_public.cls")));
        assert!(paths.iter().any(|p| p.ends_with("sub_private.cls")));
    }

    #[tokio::test]
    // EC-DEP-001, EC-DEP-008, EC-DEP-009
    async fn test_dependency_tracker_extends_edges_and_oref_storage() {
        // Extends edge dependency assertion.
        let variables_root = env::current_dir()
            .unwrap()
            .join("objectscript-tests")
            .join("variables");
        let (backend, uri) = setup_backend_and_workspace(variables_root).await;
        let project_state = backend.get_project(&uri).expect("missing project state");
        let has_superclass_dependency = {
            let project_data = project_state.data.read();
            let sub_class_id = *project_data
                .classes
                .get("SubClassOne")
                .expect("missing SubClassOne");
            project_data
                .dependency_trackers
                .get(&sub_class_id)
                .expect("missing dependency tracker for SubClassOne")
                .class_dependencies
                .iter()
                .any(|dep| dep.class_name == "SuperClass")
        };
        assert!(has_superclass_dependency);

        // Public/private oref definition storage assertion.
        let oref_root = env::current_dir()
            .unwrap()
            .join("objectscript-tests")
            .join("dependencies")
            .join("oref-usage-deps.cls");
        let (backend, uri) = setup_backend_and_workspace(oref_root.clone()).await;
        let project_state = backend.get_project(&uri).expect("missing project state");
        let project_data = project_state.data.read();
        let document_url =
            Url::from_file_path(oref_root).expect("failed to build oref fixture url");

        let class_id = *project_data
            .classes
            .get("Demo.OrefUsageDependencies")
            .expect("missing Demo.OrefUsageDependencies");

        let public_orefs = project_data
            .global_semantic_model
            .orefs
            .get(&class_id)
            .expect("missing public orefs for class");
        assert!(public_orefs
            .iter()
            .any(|oref| oref.name == "obj" && oref.class_name == "External.PublicOrefClass"));
        assert!(public_orefs.iter().any(|oref| {
            oref.name == "neverUsed" && oref.class_name == "External.UnusedOrefClass"
        }));

        let document = project_data
            .documents
            .get(&document_url)
            .expect("missing oref fixture document");
        let local_semantic_id = document
            .local_semantic_model_id
            .expect("missing local semantic id for oref fixture");
        let local_semantic = project_data
            .global_semantic_model
            .get_local_semantic(local_semantic_id)
            .expect("missing local semantic model");
        assert!(local_semantic
            .orefs
            .iter()
            .any(|oref| oref.name == "pObj" && oref.class_name == "External.PrivateOrefClass"));

        let use_point = point_for_substring(document.content.as_str(), "Do pObj.Ping()");
        let scope_id = document
            .scope_tree
            .find_current_scope(use_point)
            .expect("failed to find scope for pObj usage");
        let scope = document
            .scope_tree
            .scopes
            .get(&scope_id)
            .expect("failed to get scope by id");
        assert!(scope.private_oref_defs.contains_key("pObj"));
    }
}
