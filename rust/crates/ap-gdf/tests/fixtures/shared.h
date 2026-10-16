// Shared helpers, as asset_list_helper.h is to the real deffiles.
#include "showcase.awi"

string BuildOptions( int n )
{
	string s = "";
	for ( int i = 0; i < n; i++ )
	{
		if ( i > 0 )
			s += " | ";
		s += "opt" + i;
	}
	return s;
}

const string Blends = "Replace | Add{add} | Screen Blend{screen} |  | Multiply";
