Class test.test
{
    Method testing() {
        FOR i=1:1:y {
            SET z=z*x
            WRITE !,z
            QUIT
        }
    }
ClassMethod %FromObject(source As %RegisteredObject, useadaptor As %Boolean = 1) As %DynamicObject {
	if '$ISOBJECT(source) Return {}
    
    // %JSON.Adaptor: export via stream to avoid 
    If useadaptor && source.%Extends("%JSON.Adaptor") {
    	set stream = ##class(%Stream.TmpCharacter).%New()
        $$$ThrowOnError(source.%JSONExportToStream(stream))
        Return ##class(%DynamicObject).%FromJSON(stream)
    }
}
}
